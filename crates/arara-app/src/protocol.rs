//! Esquema interno `arara://`.
//!
//! - `arara://ui/toolbar.html` — a interface do navegador (abas, omnibox).
//! - `arara://ui/cmd?t=TOKEN&c=JSON` — canal UI → núcleo.
//! - `arara://ui/suggest?t=TOKEN&q=...` — sugestões da omnibox.
//! - `arara://newtab`, `arara://history`, `arara://about` — páginas internas.
//! - `arara://welcome` — primeira execução (buscador, relatórios, importar,
//!   navegador padrão); `arara://import` — importar de outro navegador.
//! - `arara://report` — "Site não funciona": mostra e envia o relatório.
//! - `arara://about/licencas` e `arara://about/privacidade`.
//!
//! Segurança: os endpoints `ui/cmd` e `ui/suggest` exigem um token aleatório
//! de 128 bits gerado a cada execução e embutido apenas na página da
//! interface. A página com o token só é servida como documento (nunca como
//! resposta de `fetch`), então páginas da web não conseguem lê-la.

use std::future::Future;
use std::pin::Pin;
use std::sync::Mutex;
use std::sync::mpsc::Sender;

/// Logotipo das páginas internas: o símbolo da arara-azul e "arara" (marca Arara, AraraBrand).
pub(crate) const LOGO: &str = r##"<div class="logo"><svg viewBox="0 0 24 24" aria-hidden="true"><path d="M12.8 5.4C18.6 5.2 22 9.2 22 13.9C22 17.2 20.4 19.9 17.8 21.4C18.4 19.2 18.1 17 16.8 15.4C15.3 13.6 13.3 12.8 11 12.8Z" fill="#141416"/> <path d="M11.4 13.7C13.8 13.5 15.6 14.3 16.4 16C15.3 17.8 13.5 18.8 11.4 18.9Z" fill="#3A3A42"/> <circle cx="9" cy="11" r="7" fill="#1D3B8F"/> <path d="M15.4 13.8A7 7 0 0 1 11.3 17.6" fill="none" stroke="#F2B33D" stroke-width="1.5" stroke-linecap="round"/> <circle cx="9.6" cy="8.8" r="2.2" fill="#F2B33D"/> <circle cx="10" cy="8.8" r="1.1" fill="#141416"/></svg><span>arara</span></div>"##;

use std::sync::Arc;

use arara_core::Settings;
use arara_net::SearchEngine;
use arara_storage::Store;
use servo::protocol_handler::{
    DoneChannel, FetchContext, HttpStatus, NetworkError, ProtocolHandler, Request, ResourceFetchTiming,
    Response, ResponseBody,
};
use url::Url;

mod firstrun;

use crate::i18n::{t, tf};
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
    report: crate::report::Shared,
    default_status: Mutex<Option<(std::time::Instant, arara_platform::default_browser::Status)>>,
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
        report: crate::report::Shared,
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
            report,
            default_status: Mutex::new(None),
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
                Reply::html(localize(TOOLBAR_HTML).replace("{{TOKEN}}", &self.token))
            },
            ("ui", "/popup.html") if is_document => {
                Reply::html(localize(POPUP_HTML).replace("{{TOKEN}}", &self.token))
            },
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
            ("about", "/licencas" | "/licenses") if is_document => Reply::html(firstrun::licenses_page()),
            ("about", "/privacidade" | "/privacy") if is_document => Reply::html(firstrun::privacy_page()),
            ("about", _) if is_document => Reply::html(self.about_page()),
            ("welcome", "" | "/") if is_document => Reply::html(self.welcome_page()),
            ("welcome", "/save") => {
                if !self.authorized(url) {
                    return Reply::forbidden();
                }
                Reply::html(self.welcome_save(url))
            },
            ("import", "" | "/") if is_document => Reply::html(self.import_page(None)),
            ("import", "/run") => {
                if !self.authorized(url) {
                    return Reply::forbidden();
                }
                let results = self.run_imports(url);
                Reply::html(self.import_page(Some(&results)))
            },
            ("report", "" | "/") if is_document => Reply::html(self.report_page()),
            ("report", "/send") => {
                if !self.authorized(url) {
                    return Reply::forbidden();
                }
                self.send_report(url);
                Reply::redirect_page("arara://report/sent")
            },
            ("report", "/sent") if is_document => Reply::html(self.report_sent_page()),
            ("settings", "/default") => {
                if !self.authorized(url) {
                    return Reply::forbidden();
                }
                let msg = self.make_default();
                if let Ok(mut cache) = self.default_status.lock() {
                    *cache = None;
                }
                let mut back = Url::parse("arara://settings/").expect("URL fixa válida");
                back.query_pairs_mut().append_pair("default", &msg);
                Reply::redirect_page(back.as_str())
            },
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
                Reply::html(page(t("inspect.title"), &self.inspector.page(&refresh, &style)))
            },
            ("inspect", "/refresh") => {
                if !self.authorized(url) {
                    return Reply::forbidden();
                }
                self.notify(UiMessage::Command(arara_core::Command::InspectRefresh));
                // A leitura do DOM é assíncrona: volta ao inspetor logo depois.
                Reply::html(format!(
                    r#"<!DOCTYPE html><meta http-equiv="refresh" content="1;url=arara://inspect/"><p>{}</p>"#,
                    t("common.reading_page")
                ))
            },
            ("inspect", "/style") => {
                if !self.authorized(url) {
                    return Reply::forbidden();
                }
                let Some(node) = query(url, "n").and_then(|v| v.parse().ok()) else {
                    return Reply::forbidden();
                };
                self.notify(UiMessage::Command(arara_core::Command::InspectStyle { node }));
                Reply::html(format!(
                    r#"<!DOCTYPE html><meta http-equiv="refresh" content="1;url=arara://inspect/#estilos"><p>{}</p>"#,
                    t("common.reading_style")
                ))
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
            ("settings", "" | "/") if is_document => Reply::html(
                self.settings_page(query(url, "msg").as_deref(), query(url, "default").as_deref()),
            ),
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
        s.language = query(url, "language").filter(|l| crate::i18n::Lang::from_tag(l).is_some());
        crate::i18n::set(crate::i18n::Lang::detect(s.language.as_deref()));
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

    fn settings_page(&self, msg: Option<&str>, default_msg: Option<&str>) -> String {
        let s = self.settings.lock().map(|s| s.clone()).unwrap_or_default();
        let check = |b: bool| if b { "checked" } else { "" };
        let options = self.engine_options(&s.search_engine);
        let notice = match msg {
            Some("salvo") => format!(r#"<p class="notice">{}</p>"#, t("settings.saved")),
            Some("limpo") => format!(r#"<p class="notice">{}</p>"#, t("settings.cleared")),
            _ => String::new(),
        };
        let token = escape(&self.token);
        let lang_option = |value: &str, label: &str| {
            let sel = if s.language.as_deref().unwrap_or("") == value {
                "selected"
            } else {
                ""
            };
            format!(r#"<option value="{value}" {sel}>{label}</option>"#)
        };
        let languages = format!(
            "{}{}{}",
            lang_option("", t("settings.language_auto")),
            lang_option("pt-BR", "Português (Brasil)"),
            lang_option("en", "English")
        );
        let default_section = self.default_browser_section(default_msg);
        let body = format!(
            r#"<main><h1>{title}</h1>{notice}
<form class="settings" action="arara://settings/save">
<input type="hidden" name="t" value="{token}">
<section><h2>{search}</h2>
<label>{engine} <select name="engine">{options}</select></label></section>
<section><h2>{privacy}</h2>
<label><input type="checkbox" name="shield" {}> {shield}</label>
<label><input type="checkbox" name="strip" {}> {strip}</label>
<label><input type="checkbox" name="https_only" {}> {https_only}</label>
<label><input type="checkbox" name="crash_upload" {}> {crash_upload}</label>
<p class="hint">{crash_hint}</p>
<p class="hint">{privacy_link}</p></section>
<section><h2>AraraShield</h2>
<p class="hint">{shield_hint}</p>
<label><input type="checkbox" name="shield_ads" {}> {shield_ads}</label>
<label><input type="checkbox" name="shield_tracking" {}> {shield_tracking}</label>
<label><input type="checkbox" name="shield_gambling" {}> {shield_gambling}</label>
<label><input type="checkbox" name="shield_family" {}> {shield_family}</label>
<label class="block">{shield_allow}<textarea name="shield_allow" rows="4">{}</textarea></label>
<label class="block">{shield_deny}<textarea name="shield_deny" rows="4">{}</textarea></label></section>
<section><h2>{startup}</h2>
<label><input type="checkbox" name="restore" {}> {restore}</label></section>
<section><h2>{language}</h2>
<label>{language} <select name="language">{languages}</select></label>
<p class="hint">{language_hint}</p></section>
<section><h2>{updates}</h2>
<label><input type="checkbox" name="auto_update" {}> {auto_update}</label>
<p class="hint">{updates_hint}</p></section>
<section><h2>{developer}</h2>
<label><input type="checkbox" name="devtools" {}> {devtools}</label>
<p class="hint">{devtools_hint}</p></section>
<button type="submit">{save}</button>
</form>
{default_section}
<section class="settings"><h2>{import}</h2>
<p class="hint">{import_hint}</p>
<p><a class="button" href="arara://import/">{import}</a></p></section>
<form class="settings" action="arara://settings/clear">
<input type="hidden" name="t" value="{token}">
<section><h2>{clear_title}</h2>
<label>{range} <select name="range">
<option value="hour">{hour}</option><option value="day">{day}</option>
<option value="week">{week}</option><option value="all">{all}</option></select></label>
<p class="hint">{clear_hint}</p></section>
<button type="submit">{clear_button}</button>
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
            title = t("settings.title"),
            search = t("settings.search"),
            engine = t("settings.engine"),
            privacy = t("settings.privacy"),
            shield = t("settings.shield"),
            strip = t("settings.strip"),
            https_only = t("settings.https_only"),
            crash_upload = t("settings.crash_upload"),
            crash_hint = t("settings.crash_hint"),
            privacy_link = t("settings.privacy_link"),
            shield_hint = t("settings.shield_hint"),
            shield_ads = t("settings.shield_ads"),
            shield_tracking = t("settings.shield_tracking"),
            shield_gambling = t("settings.shield_gambling"),
            shield_family = t("settings.shield_family"),
            shield_allow = t("settings.shield_allow"),
            shield_deny = t("settings.shield_deny"),
            startup = t("settings.startup"),
            restore = t("settings.restore"),
            language = t("settings.language"),
            language_hint = t("settings.language_hint"),
            updates = t("settings.updates"),
            auto_update = t("settings.auto_update"),
            updates_hint = t("settings.updates_hint"),
            developer = t("settings.developer"),
            devtools = t("settings.devtools"),
            devtools_hint = t("settings.devtools_hint"),
            save = t("settings.save"),
            import = t("settings.import"),
            import_hint = t("settings.import_hint"),
            clear_title = t("settings.clear_title"),
            range = t("settings.range"),
            hour = t("settings.range_hour"),
            day = t("settings.range_day"),
            week = t("settings.range_week"),
            all = t("settings.range_all"),
            clear_hint = t("settings.clear_hint"),
            clear_button = t("settings.clear_button"),
        );
        page(t("settings.title"), &body)
    }

    fn engine_options(&self, selected: &str) -> String {
        let mut options = String::new();
        for e in &self.engines {
            let sel = if e.keyword == selected { "selected" } else { "" };
            options.push_str(&format!(
                r#"<option value="{}" {sel}>{}</option>"#,
                escape(&e.keyword),
                escape(&e.name)
            ));
        }
        options
    }

    fn downloads_page(&self) -> String {
        use arara_download::State;
        let items = self.downloads.list();
        let token = escape(&self.token);
        let mut rows = String::new();
        for i in &items {
            let size = match (i.received, i.total) {
                (r, Some(t)) if i.state == State::InProgress => {
                    tf("downloads.of", &[&human_size(r), &human_size(t)])
                },
                (r, _) => human_size(r),
            };
            let (status, actions) = match &i.state {
                State::InProgress => (
                    tf("downloads.downloading", &[&size]),
                    format!(
                        r#"<a class="button" href="arara://downloads/cancel?id={}&t={token}">{}</a>"#,
                        i.id,
                        t("downloads.cancel")
                    ),
                ),
                State::Done => (
                    size,
                    format!(
                        r#"<a class="button" href="arara://downloads/reveal?id={}&t={token}">{}</a>"#,
                        i.id,
                        t("downloads.reveal")
                    ),
                ),
                State::Failed(e) => (tf("downloads.failed", &[&escape(e)]), String::new()),
                State::Cancelled => (t("downloads.cancelled").to_owned(), String::new()),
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
                t("downloads.generated").to_owned()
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
            format!(r#"<p class="hint">{}</p>"#, t("downloads.empty"))
        } else {
            format!(r#"<ul class="downloads">{rows}</ul>"#)
        };
        let body = format!(
            r#"{refresh}<main><h1>{}</h1>
<p class="hint">{}</p>{content}
<p><a class="button" href="arara://downloads/folder?t={token}">{}</a>
<a class="button" href="arara://downloads/clear?t={token}">{}</a></p></main>"#,
            t("downloads.title"),
            tf(
                "downloads.saved_in",
                &[&format!(
                    "<code>{}</code>",
                    escape(&self.downloads.dir().to_string_lossy())
                )]
            ),
            t("downloads.open_folder"),
            t("downloads.clear"),
        );
        page(t("downloads.title"), &body)
    }

    fn devtools_page(&self) -> String {
        let d = &self.devtools;
        let content = match (d.enabled, d.port()) {
            (false, _) => t("devtools.off").to_owned(),
            (true, None) => format!("<p>{}</p>", t("devtools.starting")),
            (true, Some(port)) => format!(
                r#"<p>{}</p>
<p>{}</p>
<p>{}</p>
<p>{}</p>
<p class="hint">{}</p>"#,
                tf("devtools.active", &[&format!("<code>127.0.0.1:{port}</code>")]),
                t("devtools.step1"),
                tf("devtools.step2", &[&port.to_string()]),
                t("devtools.step3"),
                if d.armed() {
                    t("devtools.armed")
                } else {
                    t("devtools.disarmed")
                }
            ),
        };
        let body = format!(r#"<main><h1>{}</h1>{content}</main>"#, t("devtools.title"));
        page(t("devtools.title"), &body)
    }

    fn crashes_page(&self) -> String {
        let reports = self.crashes.as_ref().map(|s| s.list()).unwrap_or_default();
        let mut items = String::new();
        for r in &reports {
            let kind = match (r.kind, r.during_shutdown) {
                (_, true) => t("crashes.on_exit"),
                (arara_core::CrashKind::Browser, false) => t("crashes.browser"),
                (arara_core::CrashKind::Content, false) => t("crashes.content"),
            };
            items.push_str(&format!(
                r#"<details class="crash"><summary><b>{}</b> · {kind} · {}</summary>
<dl><dt>{}</dt><dd>{}</dd><dt>{}</dt><dd>{} ({}/{})</dd></dl>
<pre>{}</pre></details>"#,
                format_time(r.time),
                escape(r.reason.lines().next().unwrap_or("")),
                t("crashes.page"),
                escape(r.page.as_deref().unwrap_or("—")),
                t("crashes.version"),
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
            format!(r#"<p class="hint">{}</p>"#, t("crashes.none"))
        } else {
            format!(
                r#"{items}<form action="arara://crashes/clear"><input type="hidden" name="t" value="{}">
<button type="submit">{}</button></form>"#,
                escape(&self.token),
                t("crashes.delete")
            )
        };
        use crate::crash_upload::UploadStatus;
        let sent = self.crashes.as_ref().map_or(0, |s| s.sent_count());
        let status = self.crash_upload.lock().map(|s| s.clone()).unwrap_or_default();
        let upload = match status {
            UploadStatus::NoConsent => t("crashes.no_consent").to_owned(),
            UploadStatus::NoServer => t("crashes.no_server").to_owned(),
            UploadStatus::Sending => t("crashes.sending").to_owned(),
            UploadStatus::Done(_) => tf("crashes.sent", &[&sent.to_string()]),
            UploadStatus::Failed(e) => tf("crashes.failed", &[&escape(&e)]),
        };
        let body = format!(
            r#"<main><h1>{}</h1>
<p class="hint">{upload}</p>{content}</main>"#,
            t("crashes.title")
        );
        page(t("crashes.title"), &body)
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
        let label = category.map_or(t("blocked.generic"), |c| t(&format!("blocked.cat.{}", c.id())));
        // Apostas e adulto não têm atalho de liberação: ficam na proteção
        // escolhida nas configurações (como no app AraraShield).
        let allow = match category {
            Some(c) if !matches!(c, Category::Gambling | Category::Adult) => format!(
                r#"<form action="arara://settings/allow"><input type="hidden" name="t" value="{}">
<input type="hidden" name="host" value="{}"><input type="hidden" name="url" value="{}">
<button type="submit">{}</button></form>"#,
                escape(&self.token),
                escape(&host),
                escape(&target),
                t("blocked.allow")
            ),
            _ => String::new(),
        };
        let body = format!(
            r#"<main class="blocked"><h1>{}</h1>
<p class="host">{}</p>
<dl><dt>{}</dt><dd>{}</dd><dt>{}</dt><dd>{}</dd></dl>
<p class="hint">{}</p>
<p><a href="arara://newtab/">{}</a></p>{allow}</main>"#,
            t("blocked.title"),
            escape(&host),
            t("blocked.category"),
            escape(label),
            t("blocked.rule"),
            escape(&rule),
            t("blocked.hint"),
            t("blocked.home"),
        );
        page(t("blocked.tab"), &body)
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
{logo}
<form class="search" id="f"><input id="q" autofocus placeholder="{placeholder}" autocomplete="off"></form>
<div class="grid">{grid}</div>
<p class="stats">{stats}</p>
</main>
<script>
document.getElementById("f").addEventListener("submit", async (e) => {{
  e.preventDefault();
  const q = document.getElementById("q").value;
  const r = await fetch("arara://newtab/resolve?q=" + encodeURIComponent(q));
  const target = await r.text();
  if (target) location.href = target;
}});
</script>"#,
            logo = LOGO,
            placeholder = t("toolbar.url"),
            stats = tf("newtab.blocked", &[&blocked.to_string()]),
        );
        page(t("newtab.title"), &body)
    }

    fn bookmarks_page(&self) -> String {
        let rows = self
            .store
            .as_ref()
            .and_then(|s| s.lock().ok().map(|s| bookmark_rows(&s, None, 0)))
            .unwrap_or_default();
        let table = if rows.is_empty() {
            format!(r#"<p class="empty">{}</p>"#, t("bookmarks.empty"))
        } else {
            format!("<table>{rows}</table>")
        };
        let body = format!(
            r#"<main><h1>{}</h1>{table}<p><a class="button" href="arara://import/">{}</a></p></main>"#,
            t("bookmarks.title"),
            t("bookmarks.import")
        );
        page(t("bookmarks.title"), &body)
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
            format!(r#"<p class="empty">{}</p>"#, t("history.empty"))
        } else {
            format!("<table>{rows}</table>")
        };
        let body = format!(
            r#"<main><h1>{}</h1>
<form class="toolbar" action="arara://history/"><input name="q" placeholder="{}" value="{}"></form>
{table}</main>"#,
            t("history.title"),
            t("history.search"),
            escape(q.unwrap_or(""))
        );
        page(t("history.title"), &body)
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
        if !internal_load_allowed(host, who, kind) {
            tracing::warn!(
                "página interna recusada: {host}{} ({who:?}, {kind:?})",
                url.path()
            );
            // Erro de rede, e não uma resposta 403: um `fetch()` de site
            // rejeita sem ler corpo, status ou cabeçalhos (ADR 0018).
            return Box::pin(std::future::ready(Response::network_error(
                NetworkError::ResourceLoadError("página interna recusada".into()),
            )));
        }
        let reply = self.handle(&url, is_document);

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
            r#"<!DOCTYPE html><meta http-equiv="refresh" content="0;url={0}"><a href="{0}">{1}</a>"#,
            escape(to),
            t("common.continue")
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

pub fn page(title: &str, body: &str) -> String {
    format!(
        r#"<!DOCTYPE html><html lang="{}"><head><meta charset="utf-8"><title>{}</title><style>{PAGE_CSS}</style></head><body>{body}</body></html>"#,
        crate::i18n::current().html(),
        escape(title)
    )
}

/// Troca `{{t:chave}}` (texto escapado para HTML) e `{{j:chave}}` (texto
/// como literal JSON, para scripts) pelos textos do idioma atual.
pub fn localize(template: &str) -> String {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(start) = rest.find("{{") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        let Some(end) = after.find("}}") else {
            out.push_str(&rest[start..]);
            return out;
        };
        let marker = &after[..end];
        match marker.split_once(':') {
            Some(("t", key)) => out.push_str(&escape(t(key))),
            Some(("j", key)) => out.push_str(&serde_json::to_string(t(key)).unwrap_or_default()),
            // Outros marcadores (`{{TOKEN}}`) ficam para quem chamou.
            _ => {
                out.push_str("{{");
                out.push_str(marker);
                out.push_str("}}");
            },
        }
        rest = &after[end + 2..];
    }
    out.push_str(rest);
    out
}

/// Linhas da tabela de favoritos, com as pastas abertas e recuadas.
fn bookmark_rows(store: &Store, parent: Option<i64>, depth: usize) -> String {
    let mut rows = String::new();
    if depth > 16 {
        return rows;
    }
    let indent = depth * 20;
    for b in store.bookmarks_in(parent).unwrap_or_default() {
        match &b.url {
            Some(url) => rows.push_str(&format!(
                r#"<tr><td style="padding-left:{indent}px"><a href="{}">{}</a><div class="u">{}</div></td></tr>"#,
                escape(url.as_str()),
                escape(if b.title.is_empty() { url.as_str() } else { &b.title }),
                escape(url.as_str())
            )),
            None => {
                rows.push_str(&format!(
                    r#"<tr><td style="padding-left:{indent}px"><strong>📁 {}</strong></td></tr>"#,
                    escape(&b.title)
                ));
                rows.push_str(&bookmark_rows(store, Some(b.id), depth + 1));
            },
        }
    }
    rows
}

impl AraraProtocol {
    fn about_page(&self) -> String {
        use crate::updates::UpdateStatus;
        let status = self.updates.lock().map(|s| s.clone()).unwrap_or_default();
        let update = match status {
            UpdateStatus::Disabled => t("about.update_disabled").to_owned(),
            UpdateStatus::Checking => t("about.update_checking").to_owned(),
            UpdateStatus::UpToDate => t("about.update_current").to_owned(),
            UpdateStatus::Failed(e) => tf("about.update_failed", &[&escape(&e)]),
            UpdateStatus::Ready(u) if crate::updates::installs_on_exit(&u) => {
                tf("about.update_on_exit", &[&escape(&u.version)])
            },
            UpdateStatus::Ready(u) => format!(
                r#"{} <form action="arara://about/install">
<input type="hidden" name="t" value="{}"><button type="submit">{}</button></form>"#,
                tf("about.update_ready", &[&escape(&u.version)]),
                escape(&self.token),
                t("about.install")
            ),
        };
        about_page(&update)
    }
}

fn about_page(update: &str) -> String {
    let body = format!(
        r#"<main><h1>{}</h1><dl>
<dt>{}</dt><dd>{}</dd>
<dt>{}</dt><dd>Servo 0.8 (Stylo, WebRender, SpiderMonkey)</dd>
<dt>{}</dt><dd>{} / {}</dd>
<dt>{}</dt><dd>MPL-2.0 · <a href="arara://about/licencas">{}</a></dd>
<dt>{}</dt><dd><a href="arara://about/privacidade">{}</a></dd>
<dt>{}</dt><dd>{update}</dd>
<dt>{}</dt><dd><a href="arara://crashes/">{}</a></dd>
</dl></main>"#,
        t("about.title"),
        t("about.version"),
        env!("CARGO_PKG_VERSION"),
        t("about.engine"),
        t("about.platform"),
        std::env::consts::OS,
        std::env::consts::ARCH,
        t("about.license"),
        t("about.licenses_link"),
        t("about.privacy"),
        t("about.privacy_link"),
        t("about.updates"),
        t("about.diagnostics"),
        t("about.crashes_link"),
    );
    page(t("about.title"), &body)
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
    fn localizes_ui_templates() {
        crate::i18n::set(crate::i18n::Lang::Pt);
        let html = localize(
            r#"<b title="{{t:toolbar.back}}">{{TOKEN}}</b><script>x = {{j:toolbar.find_of}};</script>{{"#,
        );
        assert_eq!(
            html,
            r#"<b title="Voltar">{{TOKEN}}</b><script>x = " de ";</script>{{"#
        );
        // Toda a barra e os pop-ups ficam sem marcadores de texto.
        for template in [TOOLBAR_HTML, POPUP_HTML] {
            let out = localize(template);
            assert!(!out.contains("{{t:") && !out.contains("{{j:"));
            assert!(out.contains("{{TOKEN}}"));
        }
    }

    #[test]
    fn internal_pages_render_in_both_languages() {
        for lang in [crate::i18n::Lang::En, crate::i18n::Lang::Pt] {
            crate::i18n::set(lang);
            let about = about_page("ok");
            assert!(about.contains("arara://about/licencas") && about.contains("arara://about/privacidade"));
            assert!(about.contains(&format!(r#"lang="{}""#, lang.html())));
            assert!(firstrun::licenses_page().contains("Mozilla Public License"));
            assert!(firstrun::privacy_page().contains("<h1>"));
        }
    }

    #[test]
    fn token_compare() {
        assert!(constant_time_eq(b"abc", b"abc"));
        assert!(!constant_time_eq(b"abc", b"abd"));
        assert!(!constant_time_eq(b"abc", b"ab"));
    }
}
