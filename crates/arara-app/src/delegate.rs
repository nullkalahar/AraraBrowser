//! Delegates do Servo: recebem notificações do motor.
//!
//! Os callbacks do Servo acontecem dentro de `Servo::spin_event_loop`. Para
//! nunca reentrar no estado do navegador durante essas chamadas, os delegates
//! só enfileiram [`EngineEvent`]s, processados logo depois pelo `Browser`.
//! As exceções são decisões síncronas (bloquear uma requisição, criar a
//! webview de um pop-up), que usam apenas estado compartilhado imutável ou de
//! empréstimo curto.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::{Rc, Weak};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use arara_privacy::{Decision, ResourceType, Shield};
use servo::{
    CreateNewWebViewRequest, Cursor, LoadStatus, NavigationRequest, OffscreenRenderingContext,
    WebResourceLoad, WebResourceResponse, WebView, WebViewDelegate, WebViewId,
};
use url::Url;
use winit::window::Window;

pub enum EngineEvent {
    UrlChanged(WebViewId, Url),
    TitleChanged(WebViewId, Option<String>),
    LoadStatus(WebViewId, LoadStatus),
    HistoryChanged(WebViewId),
    CursorChanged(Cursor),
    NewWebView {
        opener: WebViewId,
        webview: WebView,
    },
    Closed(WebViewId),
    Crashed(WebViewId, String, Option<String>),
    Blocked(WebViewId),
    /// Recarregar `WebViewId` em outra URL (ex.: sem parâmetros de rastreio).
    Redirect(WebViewId, Url),
    UiLoaded,
    ShowControl(WebViewId, servo::EmbedderControl),
    /// Navegação que é um download: baixar em vez de abrir.
    Download {
        webview: WebViewId,
        url: String,
        name: Option<String>,
    },
    /// Resultado de "localizar na página" ("atual/total").
    FindResult(String),
    HideControl(servo::EmbedderControlId),
    /// Um evento de entrada enviado à página foi tratado (WebDriver espera isso).
    InputHandled(servo::InputEventId),
}

pub type EventQueue = Rc<RefCell<VecDeque<EngineEvent>>>;

/// Delegate das abas de conteúdo.
pub struct ContentDelegate {
    pub window: Rc<Window>,
    pub events: EventQueue,
    pub shield: Rc<RefCell<Shield>>,
    pub content_ctx: Rc<OffscreenRenderingContext>,
    pub hidpi: f32,
    pub blocked_total: Arc<AtomicU64>,
    pub settings: Arc<std::sync::Mutex<arara_core::Settings>>,
    pub me: RefCell<Weak<ContentDelegate>>,
    pub inspector: Arc<crate::inspector::Inspector>,
}

impl ContentDelegate {
    fn push(&self, event: EngineEvent) {
        self.events.borrow_mut().push_back(event);
        // Garante que o loop principal processe a fila.
        self.window.request_redraw();
    }
}

/// Documento que se troca por `target` (página de bloqueio ou busca segura).
fn replace_document(target: &Url) -> String {
    // JSON de uma URL já serializada é uma string JS segura; `<` vira \u003c
    // para não fechar o <script>.
    let js = serde_json::to_string(target.as_str())
        .unwrap_or_default()
        .replace('<', "\\u003c");
    format!(
        "<!DOCTYPE html><meta charset=utf-8><title>AraraShield</title>\
         <script>location.replace({js})</script>"
    )
}

fn resource_type(destination: &str, main_frame: bool) -> ResourceType {
    if main_frame {
        return ResourceType::Document;
    }
    match destination {
        "Document" => ResourceType::Document,
        "IFrame" | "Frame" | "Embed" | "Object" => ResourceType::SubDocument,
        "Script" | "Worker" | "SharedWorker" | "ServiceWorker" | "AudioWorklet" | "PaintWorklet" => {
            ResourceType::Script
        },
        "Style" | "Xslt" => ResourceType::Stylesheet,
        "Image" => ResourceType::Image,
        "Font" => ResourceType::Font,
        "Audio" | "Video" | "Track" => ResourceType::Media,
        "Report" => ResourceType::Ping,
        "None" | "Json" | "Manifest" => ResourceType::Xhr,
        _ => ResourceType::Other,
    }
}

impl WebViewDelegate for ContentDelegate {
    /// Erros de JavaScript das páginas, para diagnóstico de compatibilidade
    /// (`ARARA_LOG=arara::console=debug`; só no log local).
    fn show_console_message(&self, webview: WebView, level: servo::ConsoleLogLevel, message: String) {
        let is_error = matches!(level, servo::ConsoleLogLevel::Error);
        self.inspector.console(webview.id(), level, &message);
        if is_error {
            let line: String = message.lines().next().unwrap_or("").chars().take(300).collect();
            tracing::debug!(target: "arara::console", "erro de página: {line}");
        }
    }

    fn notify_new_frame_ready(&self, _webview: WebView) {
        self.window.request_redraw();
    }

    fn notify_url_changed(&self, webview: WebView, url: Url) {
        self.push(EngineEvent::UrlChanged(webview.id(), url));
    }

    fn notify_page_title_changed(&self, webview: WebView, title: Option<String>) {
        self.push(EngineEvent::TitleChanged(webview.id(), title));
    }

    fn notify_load_status_changed(&self, webview: WebView, status: LoadStatus) {
        self.push(EngineEvent::LoadStatus(webview.id(), status));
    }

    fn notify_input_event_handled(
        &self,
        _webview: WebView,
        event_id: servo::InputEventId,
        _result: servo::InputEventResult,
    ) {
        self.push(EngineEvent::InputHandled(event_id));
    }

    fn notify_history_changed(&self, webview: WebView, _entries: Vec<Url>, _current: usize) {
        self.push(EngineEvent::HistoryChanged(webview.id()));
    }

    fn notify_cursor_changed(&self, _webview: WebView, cursor: Cursor) {
        self.push(EngineEvent::CursorChanged(cursor));
    }

    fn notify_closed(&self, webview: WebView) {
        self.push(EngineEvent::Closed(webview.id()));
    }

    fn notify_crashed(&self, webview: WebView, reason: String, backtrace: Option<String>) {
        self.push(EngineEvent::Crashed(webview.id(), reason, backtrace));
    }

    fn show_embedder_control(&self, webview: WebView, control: servo::EmbedderControl) {
        self.push(EngineEvent::ShowControl(webview.id(), control));
    }

    fn hide_embedder_control(&self, _webview: WebView, id: servo::EmbedderControlId) {
        self.push(EngineEvent::HideControl(id));
    }

    fn request_navigation(&self, webview: WebView, request: NavigationRequest) {
        let (strip, https_only) = self
            .settings
            .lock()
            .map(|s| (s.strip_tracking_params, s.https_only))
            .unwrap_or((true, false));
        // AraraShield: domínio bloqueado vira a página de bloqueio.
        let (blocked, safe) = {
            let shield = self.shield.borrow();
            (
                shield.check_navigation(&request.url),
                shield.safe_search(&request.url),
            )
        };
        if let Some(block) = blocked {
            tracing::info!("navegação bloqueada ({:?}): {}", block.category, request.url);
            self.blocked_total.fetch_add(1, Ordering::Relaxed);
            let page = crate::protocol::blocked_page_url(&request.url, &block);
            request.deny();
            self.push(EngineEvent::Redirect(webview.id(), page));
            return;
        }
        let mut target = request.url.clone();
        let mut changed = false;
        // Proteção familiar: SafeSearch forçado nas buscas.
        if let Some(safe) = safe {
            target = safe;
            changed = true;
        }
        // Navegações de topo perdem parâmetros de rastreamento (utm_*, fbclid…).
        if strip {
            if let Some(clean) = arara_privacy::strip_tracking_params(&target) {
                target = clean;
                changed = true;
            }
        }
        // Modo só-HTTPS: promove http:// (exceto endereços locais).
        if https_only {
            if let Some(upgraded) = arara_net::https_first::HttpsFirst::new(true).upgrade(&target) {
                target = upgraded;
                changed = true;
            }
        }
        if changed {
            request.deny();
            self.push(EngineEvent::Redirect(webview.id(), target));
        } else {
            request.allow();
        }
    }

    fn request_create_new(&self, parent: WebView, request: CreateNewWebViewRequest) {
        // `window.open` e links com `target=_blank` viram uma nova aba.
        let Some(me) = self.me.borrow().upgrade() else {
            return;
        };
        let webview = request
            .builder(self.content_ctx.clone())
            .hidpi_scale_factor(euclid::Scale::new(self.hidpi))
            .delegate(me)
            .build();
        self.push(EngineEvent::NewWebView {
            opener: parent.id(),
            webview,
        });
    }

    fn load_web_resource(&self, webview: WebView, load: WebResourceLoad) {
        let request = load.request();
        let url = request.url.as_url().clone();
        let destination = format!("{:?}", request.destination);
        let kind = resource_type(&destination, request.is_for_main_frame);
        if kind == ResourceType::Document {
            let blocked_nav = self.shield.borrow().check_navigation(&url).is_some();
            self.inspector
                .request(webview.id(), url.as_str(), "Document", blocked_nav, true);
            // Documento de topo: toda carga passa aqui, inclusive as iniciadas
            // pela omnibox e os redirecionamentos do servidor, que não passam
            // por `request_navigation`.
            let (blocked, safe) = {
                let shield = self.shield.borrow();
                (shield.check_navigation(&url), shield.safe_search(&url))
            };
            let target = match (blocked, safe) {
                (Some(block), _) => {
                    tracing::info!("navegação bloqueada ({:?}): {url}", block.category);
                    self.blocked_total.fetch_add(1, Ordering::Relaxed);
                    crate::protocol::blocked_page_url(&url, &block)
                },
                (None, Some(safe)) => safe,
                (None, None) => {
                    if let Some((target, name)) = download_target(&url) {
                        tracing::info!("download: {}", redact(&target));
                        self.push(EngineEvent::Download {
                            webview: webview.id(),
                            url: target,
                            name,
                        });
                        // 204: a navegação termina sem trocar a página atual.
                        load.intercept(
                            WebResourceResponse::new(url).status_code(http::StatusCode::NO_CONTENT),
                        )
                        .finish();
                    }
                    return;
                },
            };
            // Cancelar e chamar `load()` em seguida perde a nova carga (corrida
            // no Servo 0.8). Em vez disso, respondemos com um documento mínimo
            // que se substitui pelo destino, sem deixar entrada no histórico.
            // Ele não leva o token da UI: roda na origem do site bloqueado.
            let mut headers = http::HeaderMap::new();
            headers.insert(
                http::header::CONTENT_TYPE,
                http::HeaderValue::from_static("text/html; charset=utf-8"),
            );
            let mut intercepted = load.intercept(WebResourceResponse::new(url).headers(headers));
            intercepted.send_body_data(replace_document(&target).into_bytes());
            intercepted.finish();
            return;
        }
        let page = webview.url();
        let decision = self.shield.borrow().check(&url, page.as_ref(), kind);
        self.inspector.request(
            webview.id(),
            url.as_str(),
            &format!("{kind:?}"),
            matches!(decision, Decision::Block { .. }),
            false,
        );
        if let Decision::Block { .. } = decision {
            tracing::debug!("bloqueado: {url}");
            self.blocked_total.fetch_add(1, Ordering::Relaxed);
            load.intercept(WebResourceResponse::new(url).status_code(http::StatusCode::FORBIDDEN))
                .cancel();
            self.push(EngineEvent::Blocked(webview.id()));
        }
    }
}

/// A navegação de topo para `url` é um download? Devolve o endereço a baixar
/// e o nome sugerido. `arara://downloads/start` vem do script que trata
/// `<a download>` nas páginas (ver `ui/download.js`).
fn download_target(url: &Url) -> Option<(String, Option<String>)> {
    if url.scheme() == "arara" && url.host_str() == Some("downloads") && url.path() == "/start" {
        let get = |k: &str| {
            url.query_pairs()
                .find(|(n, _)| n == k)
                .map(|(_, v)| v.into_owned())
        };
        let target = get("url")?;
        let ok = Url::parse(&target).is_ok_and(|u| matches!(u.scheme(), "http" | "https" | "data"));
        return ok.then(|| (target, get("name").filter(|n| !n.is_empty())));
    }
    arara_download::looks_like_download(url).then(|| (url.to_string(), None))
}

/// Endereço para log, sem parâmetros (podem ter tokens) e sem dados `data:`.
fn redact(url: &str) -> String {
    if url.starts_with("data:") {
        return "data:…".into();
    }
    url.split(['?', '#']).next().unwrap_or(url).to_owned()
}

/// Delegate da webview da interface.
pub struct UiDelegate {
    pub window: Rc<Window>,
    pub events: EventQueue,
    /// `true` para a webview de pop-ups (não anuncia `UiLoaded`).
    pub popup: bool,
}

impl WebViewDelegate for UiDelegate {
    fn notify_new_frame_ready(&self, _webview: WebView) {
        self.window.request_redraw();
    }

    fn notify_load_status_changed(&self, _webview: WebView, status: LoadStatus) {
        if status == LoadStatus::Complete && !self.popup {
            self.events.borrow_mut().push_back(EngineEvent::UiLoaded);
            self.window.request_redraw();
        }
    }

    fn show_console_message(&self, _webview: WebView, _level: servo::ConsoleLogLevel, message: String) {
        tracing::info!("[ui] {message}");
    }

    fn request_navigation(&self, _webview: WebView, request: NavigationRequest) {
        // A interface nunca sai de `arara://ui/`.
        if request.url.scheme() == "arara" && request.url.host_str() == Some("ui") {
            request.allow();
        } else {
            request.deny();
        }
    }
}
