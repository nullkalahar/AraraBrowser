//! Esquema interno `arara://`.
//!
//! - `arara://ui/toolbar.html` — a interface do navegador (abas, omnibox).
//! - `arara://ui/cmd?t=TOKEN&c=JSON` — canal UI → núcleo.
//! - `arara://ui/suggest?t=TOKEN&q=...` — sugestões da omnibox.
//! - `arara://newtab`, `arara://history`, `arara://about` — páginas internas.
//!
//! Segurança: os endpoints `ui/cmd` e `ui/suggest` exigem um token aleatório
//! de 128 bits gerado a cada execução e embutido apenas na página da
//! interface. A página com o token só é servida como documento (nunca como
//! resposta de `fetch`), então páginas da web não conseguem lê-la.

use std::future::Future;
use std::pin::Pin;
use std::sync::Mutex;
use std::sync::mpsc::Sender;

use std::sync::Arc;

use arara_core::Settings;
use arara_net::SearchEngine;
use arara_storage::Store;
use servo::protocol_handler::{
    DoneChannel, FetchContext, HttpStatus, NetworkError, ProtocolHandler, Request, ResourceFetchTiming,
    Response, ResponseBody,
};
use url::Url;

use crate::ui::UiMessage;

const TOOLBAR_HTML: &str = include_str!("../ui/toolbar.html");
const POPUP_HTML: &str = include_str!("../ui/popup.html");
const PAGE_CSS: &str = include_str!("../ui/page.css");

/// Envia mensagens da UI para a thread principal e a acorda.
pub struct UiChannel {
    pub sender: Sender<UiMessage>,
    pub wake: Box<dyn Fn() + Send + Sync>,
}

pub struct AraraProtocol {
    token: String,
    channel: Mutex<UiChannel>,
    store: Option<Mutex<Store>>,
    engines: Vec<SearchEngine>,
    blocked_total: std::sync::Arc<std::sync::atomic::AtomicU64>,
    settings: Arc<Mutex<Settings>>,
    settings_path: Option<std::path::PathBuf>,
    crashes: Option<arara_core::CrashStore>,
    updates: crate::updates::SharedStatus,
    devtools: Arc<crate::devtools::DevtoolsState>,
    downloads: arara_download::Manager,
    crash_upload: crate::crash_upload::SharedStatus,
    inspector: Arc<crate::inspector::Inspector>,
}

impl AraraProtocol {
    // Cada parâmetro é um serviço compartilhado distinto; um struct só os renomearia.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        token: String,
        channel: UiChannel,
        store: Option<Store>,
        engines: Vec<SearchEngine>,
        blocked_total: std::sync::Arc<std::sync::atomic::AtomicU64>,
        settings: Arc<Mutex<Settings>>,
        settings_path: Option<std::path::PathBuf>,
        crashes: Option<arara_core::CrashStore>,
        updates: crate::updates::SharedStatus,
        devtools: Arc<crate::devtools::DevtoolsState>,
        downloads: arara_download::Manager,
        crash_upload: crate::crash_upload::SharedStatus,
        inspector: Arc<crate::inspector::Inspector>,
    ) -> Self {
        AraraProtocol {
            token,
            channel: Mutex::new(channel),
            store: store.map(Mutex::new),
            engines,
            blocked_total,
            settings,
            settings_path,
            crashes,
            updates,
            devtools,
            downloads,
            crash_upload,
            inspector,
        }
    }

    fn notify(&self, msg: UiMessage) {
        if let Ok(channel) = self.channel.lock() {
            let _ = channel.sender.send(msg);
            (channel.wake)();
        }
    }

    fn authorized(&self, url: &Url) -> bool {
        url.query_pairs()
            .find(|(k, _)| k == "t")
            .is_some_and(|(_, v)| constant_time_eq(v.as_bytes(), self.token.as_bytes()))
    }

    fn handle(&self, url: &Url, is_document: bool) -> Reply {
        let host = url.host_str().unwrap_or("");
        let path = url.path();
        match (host, path) {
            ("ui", "/toolbar.html") if is_document => {
                Reply::html(TOOLBAR_HTML.replace("{{TOKEN}}", &self.token))
            },
            ("ui", "/popup.html") if is_document => Reply::html(POPUP_HTML.replace("{{TOKEN}}", &self.token)),
            ("ui", "/cmd") => {
                if !self.authorized(url) {
                    return Reply::forbidden();
                }
                let Some(json) = query(url, "c") else {
                    return Reply::bad_request();
                };
                match serde_json::from_str::<UiMessage>(&json) {
                    Ok(msg) => {
                        self.notify(msg);
                        Reply::text("ok")
                    },
                    Err(e) => {
                        tracing::warn!("mensagem de UI inválida {json:?}: {e}");
                        Reply::bad_request()
                    },
                }
            },
            ("ui", "/suggest") => {
                if !self.authorized(url) {
                    return Reply::forbidden();
                }
                let q = query(url, "q").unwrap_or_default();
                Reply::json(self.suggest_json(&q))
            },
            ("newtab", "" | "/") if is_document => Reply::html(self.newtab_page()),
            ("newtab", "/resolve") => {
                let q = query(url, "q").unwrap_or_default();
                let target = arara_net::classify(&q, &self.engines)
                    .map(|r| r.url().to_string())
                    .unwrap_or_default();
                Reply::text(&target)
            },
            ("history", _) if is_document => {
                let q = query(url, "q");
                Reply::html(self.history_page(q.as_deref()))
            },
            ("about", "/install") => {
                if !self.authorized(url) {
                    return Reply::forbidden();
                }
                let status = self.updates.lock().map(|s| s.clone()).unwrap_or_default();
                if let crate::updates::UpdateStatus::Ready(update) = status
                    && let Err(e) = crate::updates::open_installer(&update)
                {
                    tracing::error!("não foi possível abrir o instalador: {e}");
                }
                Reply::redirect_page("arara://about/")
            },
            ("about", _) if is_document => Reply::html(self.about_page()),
            ("crashes", "" | "/") if is_document => Reply::html(self.crashes_page()),
            ("crashes", "/clear") => {
                if !self.authorized(url) {
                    return Reply::forbidden();
                }
                if let Some(store) = &self.crashes {
                    store.clear();
                }
                Reply::redirect_page("arara://crashes/")
            },
            ("bookmarks", _) if is_document => Reply::html(self.bookmarks_page()),
            ("devtools", _) if is_document => Reply::html(self.devtools_page()),
            ("inspect", "" | "/") if is_document => {
                let refresh = format!("arara://inspect/refresh?t={}", self.token);
                let style = format!("arara://inspect/style?t={}&n=", self.token);
                Reply::html(page("Inspetor", &self.inspector.page(&refresh, &style)))
            },
            ("inspect", "/refresh") => {
                if !self.authorized(url) {
                    return Reply::forbidden();
                }
                self.notify(UiMessage::Command(arara_core::Command::InspectRefresh));
                // A leitura do DOM é assíncrona: volta ao inspetor logo depois.
                Reply::html(
                    r#"<!DOCTYPE html><meta http-equiv="refresh" content="1;url=arara://inspect/"><p>Lendo a página…</p>"#
                        .to_owned(),
                )
            },
            ("inspect", "/style") => {
                if !self.authorized(url) {
                    return Reply::forbidden();
                }
                let Some(node) = query(url, "n").and_then(|v| v.parse().ok()) else {
                    return Reply::forbidden();
                };
                self.notify(UiMessage::Command(arara_core::Command::InspectStyle { node }));
                Reply::html(
                    r#"<!DOCTYPE html><meta http-equiv="refresh" content="1;url=arara://inspect/#estilos"><p>Lendo o estilo…</p>"#
                        .to_owned(),
                )
            },
            ("downloads", "" | "/") if is_document => Reply::html(self.downloads_page()),
            ("downloads", action @ ("/cancel" | "/reveal" | "/clear" | "/folder")) => {
                if !self.authorized(url) {
                    return Reply::forbidden();
                }
                let id: Option<u64> = query(url, "id").and_then(|v| v.parse().ok());
                let item = id.and_then(|id| self.downloads.list().into_iter().find(|i| i.id == id));
                match action {
                    "/cancel" => {
                        if let Some(id) = id {
                            self.downloads.cancel(id);
                        }
                    },
                    "/clear" => self.downloads.clear_finished(),
                    "/reveal" => {
                        if let Some(path) = item.and_then(|i| i.path).filter(|p| p.exists()) {
                            reveal(&path);
                        }
                    },
                    _ => open_folder(&self.downloads.dir()),
                }
                Reply::redirect_page("arara://downloads/")
            },
            ("settings", "" | "/") if is_document => {
                Reply::html(self.settings_page(query(url, "msg").as_deref()))
            },
            ("settings", "/save") => {
                if !self.authorized(url) {
                    return Reply::forbidden();
                }
                self.save_settings(url);
                Reply::redirect_page("arara://settings/?msg=salvo")
            },
            ("blocked", _) if is_document => Reply::html(self.blocked_page(url)),
            ("settings", "/allow") => {
                // "Permitir este site" na página de bloqueio.
                if !self.authorized(url) {
                    return Reply::forbidden();
                }
                let Some(host) = query(url, "host").and_then(|h| arara_privacy::arara_shield::normalize(&h))
                else {
                    return Reply::bad_request();
                };
                if let Ok(mut s) = self.settings.lock() {
                    s.shield_deny.retain(|d| d != &host);
                    if !s.shield_allow.contains(&host) {
                        s.shield_allow.push(host);
                    }
                    if let Some(path) = &self.settings_path
                        && let Err(e) = s.save(path)
                    {
                        tracing::error!("não foi possível salvar as configurações: {e}");
                    }
                }
                self.notify(UiMessage::Ui(crate::ui::UiAction::SettingsChanged));
                let back = query(url, "url")
                    .and_then(|u| Url::parse(&u).ok())
                    .filter(|u| matches!(u.scheme(), "http" | "https"))
                    .map_or_else(|| "arara://newtab/".to_owned(), String::from);
                Reply::redirect_page(&back)
            },
            ("settings", "/clear") => {
                if !self.authorized(url) {
                    return Reply::forbidden();
                }
                let since = match query(url, "range").as_deref() {
                    Some("hour") => now_secs() - 3600,
                    Some("day") => now_secs() - 86_400,
                    Some("week") => now_secs() - 7 * 86_400,
                    _ => 0,
                };
                if let Some(store) = &self.store
                    && let Ok(store) = store.lock()
                {
                    let _ = store.clear_history_since(since);
                }
                self.notify(UiMessage::Ui(crate::ui::UiAction::ClearBrowsingData { since }));
                Reply::redirect_page("arara://settings/?msg=limpo")
            },
            _ => Reply::not_found(),
        }
    }

    fn save_settings(&self, url: &Url) {
        let checked = |k: &str| query(url, k).is_some_and(|v| v == "on");
        let Ok(mut s) = self.settings.lock() else { return };
        if let Some(engine) = query(url, "engine")
            && self.engines.iter().any(|e| e.keyword == engine)
        {
            s.search_engine = engine;
        }
        s.shield_enabled = checked("shield");
        s.https_only = checked("https_only");
        s.restore_session = checked("restore");
        s.strip_tracking_params = checked("strip");
        s.shield_ads = checked("shield_ads");
        s.shield_tracking = checked("shield_tracking");
        s.shield_gambling = checked("shield_gambling");
        s.shield_family = checked("shield_family");
        s.devtools_enabled = checked("devtools");
        s.crash_upload = checked("crash_upload");
        s.auto_install_updates = checked("auto_update");
        crate::updates::set_install_on_exit(s.auto_install_updates);
        let domains = |k: &str| -> Vec<String> {
            let mut v: Vec<String> = query(url, k)
                .unwrap_or_default()
                .split(|c: char| c.is_whitespace() || c == ',')
                .filter_map(arara_privacy::arara_shield::normalize)
                .collect();
            v.sort();
            v.dedup();
            v
        };
        s.shield_allow = domains("shield_allow");
        s.shield_deny = domains("shield_deny");
        if let Some(path) = &self.settings_path
            && let Err(e) = s.save(path)
        {
            tracing::error!("não foi possível salvar as configurações: {e}");
        }
        drop(s);
        self.notify(UiMessage::Ui(crate::ui::UiAction::SettingsChanged));
    }

    fn settings_page(&self, msg: Option<&str>) -> String {
        let s = self.settings.lock().map(|s| s.clone()).unwrap_or_default();
        let check = |b: bool| if b { "checked" } else { "" };
        let mut options = String::new();
        for e in &self.engines {
            let sel = if e.keyword == s.search_engine {
                "selected"
            } else {
                ""
            };
            options.push_str(&format!(
                r#"<option value="{}" {sel}>{}</option>"#,
                escape(&e.keyword),
                escape(&e.name)
            ));
        }
        let notice = match msg {
            Some("salvo") => r#"<p class="notice">Configurações salvas.</p>"#,
            Some("limpo") => r#"<p class="notice">Dados de navegação apagados.</p>"#,
            _ => "",
        };
        let token = escape(&self.token);
        let body = format!(
            r#"<main><h1>Configurações</h1>{notice}
<form class="settings" action="arara://settings/save">
<input type="hidden" name="t" value="{token}">
<section><h2>Busca</h2>
<label>Buscador padrão <select name="engine">{options}</select></label></section>
<section><h2>Privacidade e segurança</h2>
<label><input type="checkbox" name="shield" {}> Bloquear rastreadores e anúncios</label>
<label><input type="checkbox" name="strip" {}> Remover parâmetros de rastreamento dos links (utm_*, fbclid…)</label>
<label><input type="checkbox" name="https_only" {}> Usar sempre HTTPS (modo só-HTTPS)</label>
<label><input type="checkbox" name="crash_upload" {}> Enviar relatórios de travamento para ajudar a corrigir o Arara</label>
<p class="hint">Vai o motivo do travamento, a versão, o sistema e o endereço da página sem parâmetros. Caminhos da sua pasta pessoal são removidos. Veja os relatórios em <a href="arara://crashes/">arara://crashes</a>.</p></section>
<section><h2>AraraShield</h2>
<p class="hint">Bloqueio por domínio, com as mesmas categorias do app AraraShield.</p>
<label><input type="checkbox" name="shield_ads" {}> Publicidade e pop-ups</label>
<label><input type="checkbox" name="shield_tracking" {}> Rastreadores e telemetria</label>
<label><input type="checkbox" name="shield_gambling" {}> Apostas e cassinos</label>
<label><input type="checkbox" name="shield_family" {}> Proteção familiar (conteúdo adulto e SafeSearch)</label>
<label class="block">Sempre permitir (um domínio por linha)<textarea name="shield_allow" rows="4">{}</textarea></label>
<label class="block">Sempre bloquear (um domínio por linha)<textarea name="shield_deny" rows="4">{}</textarea></label></section>
<section><h2>Ao iniciar</h2>
<label><input type="checkbox" name="restore" {}> Reabrir as abas da sessão anterior</label></section>
<section><h2>Atualizações</h2>
<label><input type="checkbox" name="auto_update" {}> Instalar atualizações automaticamente ao fechar o Arara</label>
<p class="hint">Só pacotes com assinatura e SHA-256 verificados. Veja <a href="arara://about/">arara://about</a>.</p></section>
<section><h2>Desenvolvedor</h2>
<label><input type="checkbox" name="devtools" {}> Ativar ferramentas de desenvolvedor (vale ao reiniciar)</label>
<p class="hint">Escuta só em 127.0.0.1 e aceita conexão apenas depois de F12. Veja <a href="arara://devtools/">arara://devtools</a>.</p></section>
<button type="submit">Salvar</button>
</form>
<form class="settings" action="arara://settings/clear">
<input type="hidden" name="t" value="{token}">
<section><h2>Limpar dados de navegação</h2>
<label>Período <select name="range">
<option value="hour">Última hora</option><option value="day">Últimas 24 horas</option>
<option value="week">Últimos 7 dias</option><option value="all">Todo o período</option></select></label>
<p class="hint">Apaga o histórico do período. "Todo o período" também apaga cookies e dados de sites.</p></section>
<button type="submit">Limpar dados</button>
</form></main>"#,
            check(s.shield_enabled),
            check(s.strip_tracking_params),
            check(s.https_only),
            check(s.crash_upload),
            check(s.shield_ads),
            check(s.shield_tracking),
            check(s.shield_gambling),
            check(s.shield_family),
            escape(&s.shield_allow.join("\n")),
            escape(&s.shield_deny.join("\n")),
            check(s.restore_session),
            check(s.auto_install_updates),
            check(s.devtools_enabled),
        );
        page("Configurações", &body)
    }

    fn downloads_page(&self) -> String {
        use arara_download::State;
        let items = self.downloads.list();
        let token = escape(&self.token);
        let mut rows = String::new();
        for i in &items {
            let size = match (i.received, i.total) {
                (r, Some(t)) if i.state == State::InProgress => {
                    format!("{} de {}", human_size(r), human_size(t))
                },
                (r, _) => human_size(r),
            };
            let (status, actions) = match &i.state {
                State::InProgress => (
                    format!("Baixando · {size}"),
                    format!(
                        r#"<a class="button" href="arara://downloads/cancel?id={}&t={token}">Cancelar</a>"#,
                        i.id
                    ),
                ),
                State::Done => (
                    size,
                    format!(
                        r#"<a class="button" href="arara://downloads/reveal?id={}&t={token}">Mostrar na pasta</a>"#,
                        i.id
                    ),
                ),
                State::Failed(e) => (format!("Falhou: {}", escape(e)), String::new()),
                State::Cancelled => ("Cancelado".to_owned(), String::new()),
            };
            let bar = match (i.state == State::InProgress, i.total) {
                (true, Some(t)) if t > 0 => format!(
                    r#"<progress max="100" value="{}"></progress>"#,
                    (i.received * 100 / t).min(100)
                ),
                (true, _) => r#"<progress></progress>"#.to_owned(),
                _ => String::new(),
            };
            let source = if i.url.starts_with("data:") {
                "gerado pela página".to_owned()
            } else {
                escape(&i.url)
            };
            rows.push_str(&format!(
                r#"<li class="download"><div><b>{}</b><span class="hint">{source}</span>{bar}<span>{status}</span></div><div>{actions}</div></li>"#,
                escape(&i.file_name)
            ));
        }
        let active = items.iter().any(|i| i.state == State::InProgress);
        // Enquanto houver downloads em andamento, a página se atualiza sozinha.
        let refresh = if active {
            r#"<meta http-equiv="refresh" content="1">"#
        } else {
            ""
        };
        let content = if items.is_empty() {
            r#"<p class="hint">Nenhum download nesta sessão.</p>"#.to_owned()
        } else {
            format!(r#"<ul class="downloads">{rows}</ul>"#)
        };
        let body = format!(
            r#"{refresh}<main><h1>Downloads</h1>
<p class="hint">Salvos em <code>{}</code>.</p>{content}
<p><a class="button" href="arara://downloads/folder?t={token}">Abrir pasta</a>
<a class="button" href="arara://downloads/clear?t={token}">Limpar lista</a></p></main>"#,
            escape(&self.downloads.dir().to_string_lossy()),
        );
        page("Downloads", &body)
    }

    fn devtools_page(&self) -> String {
        let d = &self.devtools;
        let content = match (d.enabled, d.port()) {
            (false, _) => r#"<p>As ferramentas de desenvolvedor estão desligadas.</p>
<p class="hint">Ative em <a href="arara://settings/">Configurações › Desenvolvedor</a> e reinicie o Arara,
ou inicie com <code>--devtools</code>.</p>"#
                .to_owned(),
            (true, None) => r#"<p>O servidor está iniciando…</p>"#.to_owned(),
            (true, Some(port)) => format!(
                r#"<p>Servidor ativo em <code>127.0.0.1:{port}</code>.</p>
<p>1. Abra o Firefox e vá em <code>about:debugging</code>.</p>
<p>2. Em <b>Configurar</b>, adicione <code>localhost:{port}</code> e clique em <b>Conectar</b>.</p>
<p>3. Escolha a aba que quer inspecionar.</p>
<p class="hint">{}</p>"#,
                if d.armed() {
                    "Conexões liberadas por 2 minutos a partir de agora."
                } else {
                    "Conexões bloqueadas: pressione F12 (ou Cmd/Ctrl+Alt+I) para liberá-las por 2 minutos."
                }
            ),
        };
        let body = format!(r#"<main><h1>Ferramentas de desenvolvedor</h1>{content}</main>"#);
        page("Ferramentas de desenvolvedor", &body)
    }

    fn crashes_page(&self) -> String {
        let reports = self.crashes.as_ref().map(|s| s.list()).unwrap_or_default();
        let mut items = String::new();
        for r in &reports {
            let kind = match (r.kind, r.during_shutdown) {
                (_, true) => "Ao fechar",
                (arara_core::CrashKind::Browser, false) => "Navegador",
                (arara_core::CrashKind::Content, false) => "Página",
            };
            items.push_str(&format!(
                r#"<details class="crash"><summary><b>{}</b> · {kind} · {}</summary>
<dl><dt>Página</dt><dd>{}</dd><dt>Versão</dt><dd>{} ({}/{})</dd></dl>
<pre>{}</pre></details>"#,
                format_time(r.time),
                escape(r.reason.lines().next().unwrap_or("")),
                escape(r.page.as_deref().unwrap_or("—")),
                escape(&r.version),
                escape(&r.os),
                escape(&r.arch),
                escape(&format!(
                    "{}\n\n{}",
                    r.reason,
                    r.backtrace.as_deref().unwrap_or("")
                )),
            ));
        }
        let content = if reports.is_empty() {
            r#"<p class="hint">Nenhum travamento registrado.</p>"#.to_owned()
        } else {
            format!(
                r#"{items}<form action="arara://crashes/clear"><input type="hidden" name="t" value="{}">
<button type="submit">Apagar relatórios</button></form>"#,
                escape(&self.token)
            )
        };
        use crate::crash_upload::UploadStatus;
        let sent = self.crashes.as_ref().map_or(0, |s| s.sent_count());
        let status = self.crash_upload.lock().map(|s| s.clone()).unwrap_or_default();
        let upload = match status {
            UploadStatus::NoConsent => "Ficam só neste computador. Para enviá-los e ajudar a corrigir o Arara, \
                ative em <a href=\"arara://settings/\">Configurações › Privacidade</a>."
                .to_owned(),
            UploadStatus::NoServer => {
                "Envio autorizado, mas o servidor de relatórios ainda não está disponível: ficam neste computador.".to_owned()
            },
            UploadStatus::Sending => "Enviando…".to_owned(),
            UploadStatus::Done(_) => format!("Envio autorizado. {sent} relatório(s) enviado(s)."),
            UploadStatus::Failed(e) => format!("Envio autorizado, mas falhou ({}); tentaremos de novo na próxima abertura.", escape(&e)),
        };
        let body = format!(
            r#"<main><h1>Relatórios de travamento</h1>
<p class="hint">{upload}</p>{content}</main>"#
        );
        page("Relatórios de travamento", &body)
    }

    fn blocked_page(&self, url: &Url) -> String {
        use arara_privacy::arara_shield::Category;
        let target = query(url, "url").unwrap_or_default();
        let host = Url::parse(&target)
            .ok()
            .and_then(|u| u.host_str().map(str::to_owned))
            .unwrap_or_default();
        let category = query(url, "cat").as_deref().and_then(Category::from_id);
        let rule = query(url, "rule").unwrap_or_default();
        let label = category.map_or("Bloqueado", Category::label);
        // Apostas e adulto não têm atalho de liberação: ficam na proteção
        // escolhida nas configurações (como no app AraraShield).
        let allow = match category {
            Some(c) if !matches!(c, Category::Gambling | Category::Adult) => format!(
                r#"<form action="arara://settings/allow"><input type="hidden" name="t" value="{}">
<input type="hidden" name="host" value="{}"><input type="hidden" name="url" value="{}">
<button type="submit">Permitir este site</button></form>"#,
                escape(&self.token),
                escape(&host),
                escape(&target)
            ),
            _ => String::new(),
        };
        let body = format!(
            r#"<main class="blocked"><h1>Site bloqueado pelo AraraShield</h1>
<p class="host">{}</p>
<dl><dt>Categoria</dt><dd>{}</dd><dt>Regra</dt><dd>{}</dd></dl>
<p class="hint">Você pode mudar as categorias e as listas em <a href="arara://settings/">Configurações</a>.</p>
<p><a href="arara://newtab/">Ir para a página inicial</a></p>{allow}</main>"#,
            escape(&host),
            escape(label),
            escape(&rule),
        );
        page("Site bloqueado", &body)
    }

    fn suggest_json(&self, q: &str) -> String {
        let Some(store) = &self.store else {
            return "[]".into();
        };
        let Ok(store) = store.lock() else {
            return "[]".into();
        };
        let items = store.suggest(q, 6).unwrap_or_default();
        let list: Vec<_> = items
            .into_iter()
            .map(|s| {
                serde_json::json!({
                    "url": s.url.as_str(),
                    "title": s.title,
                    "bookmarked": s.bookmarked,
                })
            })
            .collect();
        serde_json::to_string(&list).unwrap_or_else(|_| "[]".into())
    }

    fn newtab_page(&self) -> String {
        let sites = self
            .store
            .as_ref()
            .and_then(|s| s.lock().ok().and_then(|s| s.top_sites(12).ok()))
            .unwrap_or_default();
        let mut grid = String::new();
        for site in &sites {
            let host = site.url.host_str().unwrap_or("").trim_start_matches("www.");
            let name = if site.title.is_empty() {
                host
            } else {
                site.title.as_str()
            };
            let letter = name
                .chars()
                .find(|c| c.is_alphanumeric())
                .unwrap_or('?')
                .to_uppercase()
                .to_string();
            grid.push_str(&format!(
                r#"<a class="site" href="{}"><div class="letter">{}</div><div class="name">{}</div></a>"#,
                escape(site.url.as_str()),
                escape(&letter),
                escape(name)
            ));
        }
        let blocked = self.blocked_total.load(std::sync::atomic::Ordering::Relaxed);
        let body = format!(
            r#"<main>
<div class="logo"><span>a</span><span>r</span><span>ara</span></div>
<form class="search" id="f"><input id="q" autofocus placeholder="Pesquise ou digite um endereço" autocomplete="off"></form>
<div class="grid">{grid}</div>
<p class="stats">{blocked} rastreadores e anúncios bloqueados nesta sessão</p>
</main>
<script>
document.getElementById("f").addEventListener("submit", async (e) => {{
  e.preventDefault();
  const q = document.getElementById("q").value;
  const r = await fetch("arara://newtab/resolve?q=" + encodeURIComponent(q));
  const target = await r.text();
  if (target) location.href = target;
}});
</script>"#
        );
        page("Nova aba", &body)
    }

    fn bookmarks_page(&self) -> String {
        let items = self
            .store
            .as_ref()
            .and_then(|s| s.lock().ok().and_then(|s| s.bookmarks_in(None).ok()))
            .unwrap_or_default();
        let mut rows = String::new();
        for b in items {
            match &b.url {
                Some(url) => rows.push_str(&format!(
                    r#"<tr><td><a href="{}">{}</a><div class="u">{}</div></td></tr>"#,
                    escape(url.as_str()),
                    escape(if b.title.is_empty() {
                        url.as_str()
                    } else {
                        &b.title
                    }),
                    escape(url.as_str())
                )),
                None => rows.push_str(&format!(
                    "<tr><td><strong>{}</strong></td></tr>",
                    escape(&b.title)
                )),
            }
        }
        let table = if rows.is_empty() {
            r#"<p class="empty">Nenhum favorito ainda. Use a estrela na barra de endereço (⌘D).</p>"#
                .to_owned()
        } else {
            format!("<table>{rows}</table>")
        };
        page("Favoritos", &format!("<main><h1>Favoritos</h1>{table}</main>"))
    }

    fn history_page(&self, q: Option<&str>) -> String {
        let entries = self
            .store
            .as_ref()
            .and_then(|s| s.lock().ok().and_then(|s| s.history(q, 300).ok()))
            .unwrap_or_default();
        let mut rows = String::new();
        for e in &entries {
            let title = if e.title.is_empty() {
                e.url.as_str()
            } else {
                e.title.as_str()
            };
            rows.push_str(&format!(
                r#"<tr><td class="time">{}</td><td><a href="{}">{}</a><div class="u">{}</div></td></tr>"#,
                format_time(e.last_visit),
                escape(e.url.as_str()),
                escape(title),
                escape(e.url.as_str()),
            ));
        }
        let table = if rows.is_empty() {
            r#"<p class="empty">Nenhuma página no histórico.</p>"#.to_owned()
        } else {
            format!("<table>{rows}</table>")
        };
        let body = format!(
            r#"<main><h1>Histórico</h1>
<form class="toolbar" action="arara://history/"><input name="q" placeholder="Pesquisar no histórico" value="{}"></form>
{table}</main>"#,
            escape(q.unwrap_or(""))
        );
        page("Histórico", &body)
    }
}

/// Quem pediu uma página interna. O Servo dá origem opaca às cargas do
/// próprio navegador e também a `arara:`, `file:`, `data:` e iframes com
/// `sandbox`; só sites `http(s)` têm origem com esquema, host e porta.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Initiator {
    Opaque,
    Web,
}

/// Que tipo de carga é.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoadKind {
    TopLevel,
    Frame,
    Subresource,
}

/// Páginas que um site pode abrir em navegação de topo: a de bloqueio, para
/// a qual o próprio AraraShield redireciona a partir da origem do site.
const WEB_REACHABLE: &[&str] = &["blocked"];

/// Regras de acesso às páginas `arara://`:
/// - nenhuma vai dentro de frame (nenhuma página interna usa iframe; evita
///   clickjacking em `arara://settings` embutido por um site);
/// - sites não as leem por `fetch` nem navegam até elas, exceto a de bloqueio;
/// - páginas com dados (histórico, favoritos…) só saem como documento
///   (`handle`, `is_document`), e os comandos exigem o token (`authorized`).
pub fn internal_load_allowed(host: &str, initiator: Initiator, kind: LoadKind) -> bool {
    match (initiator, kind) {
        (_, LoadKind::Frame) => false,
        (Initiator::Web, LoadKind::TopLevel) => WEB_REACHABLE.contains(&host),
        (Initiator::Web, LoadKind::Subresource) => false,
        (Initiator::Opaque, _) => true,
    }
}

fn initiator(request: &Request) -> Initiator {
    use servo::origin::{ImmutableOrigin, RequestOrigin};
    let origin = match &request.origin {
        RequestOrigin::Origin(o) => Some(o),
        RequestOrigin::Client => request.client.as_ref().and_then(|c| match &c.origin {
            RequestOrigin::Origin(o) => Some(o),
            RequestOrigin::Client => None,
        }),
    };
    match origin {
        Some(ImmutableOrigin::Tuple(..)) => Initiator::Web,
        None | Some(ImmutableOrigin::Opaque(_)) => Initiator::Opaque,
    }
}

impl ProtocolHandler for AraraProtocol {
    fn load<'a>(
        &'a self,
        request: &'a mut Request,
        _done_chan: &mut DoneChannel,
        _context: &FetchContext,
    ) -> Pin<Box<dyn Future<Output = Response> + Send + 'a>> {
        let servo_url = request.current_url();
        let url = servo_url.as_url().clone();
        let destination = format!("{:?}", request.destination);
        let is_document = destination == "Document";
        let nested = request
            .client
            .as_ref()
            .is_some_and(|c| c.is_nested_browsing_context);
        let kind = match destination.as_str() {
            "Document" if !nested => LoadKind::TopLevel,
            "Document" | "IFrame" | "Frame" | "Embed" | "Object" => LoadKind::Frame,
            _ => LoadKind::Subresource,
        };
        let who = initiator(request);
        let host = url.host_str().unwrap_or("");
        let reply = if internal_load_allowed(host, who, kind) {
            self.handle(&url, is_document)
        } else {
            tracing::warn!(
                "página interna recusada: {host}{} ({who:?}, {kind:?})",
                url.path()
            );
            Reply::forbidden()
        };

        let response = if reply.status == 404 {
            Response::network_error(NetworkError::ResourceLoadError(
                "página interna inexistente".into(),
            ))
        } else {
            let mut response = Response::new(servo_url, ResourceFetchTiming::new(request.timing_type()));
            *response.body.lock() = ResponseBody::Done(reply.body.into_bytes());
            if let Ok(value) = http::HeaderValue::from_str(reply.content_type) {
                response.headers.insert(http::header::CONTENT_TYPE, value);
            }
            response.headers.insert(
                http::header::CONTENT_SECURITY_POLICY,
                http::HeaderValue::from_static(
                    "default-src 'self' arara:; script-src 'unsafe-inline' arara:; \
                     style-src 'unsafe-inline' arara:; img-src * data:; connect-src arara:",
                ),
            );
            response.headers.insert(
                http::header::CACHE_CONTROL,
                http::HeaderValue::from_static("no-store"),
            );
            response.status = HttpStatus::new_raw(reply.status, Vec::new());
            response
        };
        Box::pin(std::future::ready(response))
    }

    fn is_fetchable(&self) -> bool {
        true
    }

    fn is_secure(&self) -> bool {
        true
    }
}

struct Reply {
    status: u16,
    content_type: &'static str,
    body: String,
}

impl Reply {
    fn html(body: String) -> Self {
        Reply {
            status: 200,
            content_type: "text/html; charset=utf-8",
            body,
        }
    }
    fn text(body: &str) -> Self {
        Reply {
            status: 200,
            content_type: "text/plain; charset=utf-8",
            body: body.to_owned(),
        }
    }
    fn json(body: String) -> Self {
        Reply {
            status: 200,
            content_type: "application/json",
            body,
        }
    }
    fn forbidden() -> Self {
        Reply {
            status: 403,
            content_type: "text/plain",
            body: "proibido".into(),
        }
    }
    fn bad_request() -> Self {
        Reply {
            status: 400,
            content_type: "text/plain",
            body: "requisição inválida".into(),
        }
    }
    /// Página que redireciona (o fetch do Servo não segue `Location` de esquemas próprios).
    fn redirect_page(to: &str) -> Self {
        Reply::html(format!(
            r#"<!DOCTYPE html><meta http-equiv="refresh" content="0;url={0}"><a href="{0}">Continuar</a>"#,
            escape(to)
        ))
    }
    fn not_found() -> Self {
        Reply {
            status: 404,
            content_type: "text/plain",
            body: String::new(),
        }
    }
}

fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Endereço da página de bloqueio para uma navegação barrada.
pub fn blocked_page_url(target: &Url, block: &arara_privacy::arara_shield::Block) -> Url {
    let mut page = Url::parse("arara://blocked/").expect("URL fixa válida");
    page.query_pairs_mut()
        .append_pair("url", target.as_str())
        .append_pair("cat", block.category.id())
        .append_pair("rule", &block.rule);
    page
}

fn query(url: &Url, key: &str) -> Option<String> {
    url.query_pairs()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.into_owned())
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

pub fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

fn page(title: &str, body: &str) -> String {
    format!(
        r#"<!DOCTYPE html><html lang="pt-BR"><head><meta charset="utf-8"><title>{}</title><style>{PAGE_CSS}</style></head><body>{body}</body></html>"#,
        escape(title)
    )
}

impl AraraProtocol {
    fn about_page(&self) -> String {
        use crate::updates::UpdateStatus;
        let status = self.updates.lock().map(|s| s.clone()).unwrap_or_default();
        let update = match status {
            UpdateStatus::Disabled => {
                "Verificação desligada (sem servidor de lançamentos configurado)".to_owned()
            },
            UpdateStatus::Checking => "Verificando…".to_owned(),
            UpdateStatus::UpToDate => "O Arara está atualizado".to_owned(),
            UpdateStatus::Failed(e) => format!("Falha na verificação: {}", escape(&e)),
            UpdateStatus::Ready(u) if crate::updates::installs_on_exit(&u) => format!(
                "Versão {} pronta (assinatura e SHA-256 verificados). Ela será instalada quando você fechar o Arara.",
                escape(&u.version)
            ),
            UpdateStatus::Ready(u) => format!(
                r#"Versão {} pronta (assinatura e SHA-256 verificados). <form action="arara://about/install">
<input type="hidden" name="t" value="{}"><button type="submit">Instalar</button></form>"#,
                escape(&u.version),
                escape(&self.token)
            ),
        };
        about_page(&update)
    }
}

fn about_page(update: &str) -> String {
    let body = format!(
        r#"<main><h1>Sobre o Arara</h1><dl>
<dt>Versão</dt><dd>{}</dd>
<dt>Motor</dt><dd>Servo 0.8 (Stylo, WebRender, SpiderMonkey)</dd>
<dt>Plataforma</dt><dd>{} / {}</dd>
<dt>Licença</dt><dd>MPL-2.0</dd>
<dt>Atualizações</dt><dd>{update}</dd>
<dt>Diagnóstico</dt><dd><a href="arara://crashes/">Relatórios de travamento</a></dd>
</dl></main>"#,
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH
    );
    page("Sobre o Arara", &body)
}

/// Data/hora local simplificada (UTC) para a tabela de histórico.
fn format_time(secs: i64) -> String {
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    // Conversão civil de dias desde 1970 (algoritmo de Howard Hinnant).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{d:02}/{m:02}/{y} {:02}:{:02}", rem / 3600, (rem % 3600) / 60)
}

fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut v = bytes as f64;
    let mut unit = "B";
    for u in UNITS {
        if v < 1024.0 {
            break;
        }
        v /= 1024.0;
        unit = u;
    }
    format!("{v:.1} {unit}").replace('.', ",")
}

/// Mostra o arquivo no gerenciador de arquivos do sistema.
fn reveal(path: &std::path::Path) {
    let result = if cfg!(target_os = "macos") {
        std::process::Command::new("/usr/bin/open")
            .arg("-R")
            .arg(path)
            .spawn()
    } else if cfg!(windows) {
        let mut arg = std::ffi::OsString::from("/select,");
        arg.push(path);
        std::process::Command::new("explorer").arg(arg).spawn()
    } else {
        return open_folder(path.parent().unwrap_or(path));
    };
    if let Err(e) = result {
        tracing::warn!("não foi possível mostrar o arquivo: {e}");
    }
}

fn open_folder(dir: &std::path::Path) {
    let program = if cfg!(target_os = "macos") {
        "/usr/bin/open"
    } else if cfg!(windows) {
        "explorer"
    } else {
        "xdg-open"
    };
    if let Err(e) = std::process::Command::new(program).arg(dir).spawn() {
        tracing::warn!("não foi possível abrir a pasta: {e}");
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn web_pages_cannot_frame_fetch_or_open_internal_pages() {
        use super::{Initiator::*, LoadKind::*, internal_load_allowed as ok};
        // Navegador (omnibox, F12) e páginas internas: tudo, menos frames.
        assert!(ok("settings", Opaque, TopLevel));
        assert!(ok("ui", Opaque, Subresource));
        assert!(!ok("settings", Opaque, Frame));
        // Sites: nada de frame, fetch ou navegação, exceto a página de bloqueio.
        assert!(!ok("settings", Web, Frame));
        assert!(!ok("ui", Web, Subresource));
        assert!(!ok("history", Web, TopLevel));
        assert!(ok("blocked", Web, TopLevel));
        assert!(!ok("blocked", Web, Frame));
    }

    use super::*;

    #[test]
    fn escapes_html() {
        assert_eq!(
            escape(r#"<a href="x">'&'</a>"#),
            "&lt;a href=&quot;x&quot;&gt;&#39;&amp;&#39;&lt;/a&gt;"
        );
    }

    #[test]
    fn formats_dates() {
        assert_eq!(format_time(0), "01/01/1970 00:00");
        assert_eq!(format_time(1_764_850_000), "04/12/2025 12:06");
    }

    #[test]
    fn token_compare() {
        assert!(constant_time_eq(b"abc", b"abc"));
        assert!(!constant_time_eq(b"abc", b"abd"));
        assert!(!constant_time_eq(b"abc", b"ab"));
    }
}
