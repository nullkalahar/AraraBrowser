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

use arara_net::SearchEngine;
use arara_storage::Store;
use servo::protocol_handler::{
    DoneChannel, FetchContext, HttpStatus, NetworkError, ProtocolHandler, Request,
    ResourceFetchTiming, Response, ResponseBody,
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
}

impl AraraProtocol {
    pub fn new(
        token: String,
        channel: UiChannel,
        store: Option<Store>,
        engines: Vec<SearchEngine>,
        blocked_total: std::sync::Arc<std::sync::atomic::AtomicU64>,
    ) -> Self {
        AraraProtocol {
            token,
            channel: Mutex::new(channel),
            store: store.map(Mutex::new),
            engines,
            blocked_total,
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
                let Some(json) = query(url, "c") else { return Reply::bad_request() };
                match serde_json::from_str::<UiMessage>(&json) {
                    Ok(msg) => {
                        if let Ok(channel) = self.channel.lock() {
                            let _ = channel.sender.send(msg);
                            (channel.wake)();
                        }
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
            ("newtab", "" | "/") => Reply::html(self.newtab_page()),
            ("newtab", "/resolve") => {
                let q = query(url, "q").unwrap_or_default();
                let target = arara_net::classify(&q, &self.engines)
                    .map(|r| r.url().to_string())
                    .unwrap_or_default();
                Reply::text(&target)
            },
            ("history", _) => {
                let q = query(url, "q");
                Reply::html(self.history_page(q.as_deref()))
            },
            ("about", _) => Reply::html(about_page()),
            _ => Reply::not_found(),
        }
    }

    fn suggest_json(&self, q: &str) -> String {
        let Some(store) = &self.store else { return "[]".into() };
        let Ok(store) = store.lock() else { return "[]".into() };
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
            let name = if site.title.is_empty() { host } else { site.title.as_str() };
            let letter = name.chars().find(|c| c.is_alphanumeric()).unwrap_or('?').to_uppercase().to_string();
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

    fn history_page(&self, q: Option<&str>) -> String {
        let entries = self
            .store
            .as_ref()
            .and_then(|s| s.lock().ok().and_then(|s| s.history(q, 300).ok()))
            .unwrap_or_default();
        let mut rows = String::new();
        for e in &entries {
            let title = if e.title.is_empty() { e.url.as_str() } else { e.title.as_str() };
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

impl ProtocolHandler for AraraProtocol {
    fn load<'a>(
        &'a self,
        request: &'a mut Request,
        _done_chan: &mut DoneChannel,
        _context: &FetchContext,
    ) -> Pin<Box<dyn Future<Output = Response> + Send + 'a>> {
        let servo_url = request.current_url();
        let url = servo_url.as_url().clone();
        let is_document = format!("{:?}", request.destination) == "Document";
        let reply = self.handle(&url, is_document);

        let response = if reply.status == 404 {
            Response::network_error(NetworkError::ResourceLoadError("página interna inexistente".into()))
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
            response.headers.insert(http::header::CACHE_CONTROL, http::HeaderValue::from_static("no-store"));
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
        Reply { status: 200, content_type: "text/html; charset=utf-8", body }
    }
    fn text(body: &str) -> Self {
        Reply { status: 200, content_type: "text/plain; charset=utf-8", body: body.to_owned() }
    }
    fn json(body: String) -> Self {
        Reply { status: 200, content_type: "application/json", body }
    }
    fn forbidden() -> Self {
        Reply { status: 403, content_type: "text/plain", body: "proibido".into() }
    }
    fn bad_request() -> Self {
        Reply { status: 400, content_type: "text/plain", body: "requisição inválida".into() }
    }
    fn not_found() -> Self {
        Reply { status: 404, content_type: "text/plain", body: String::new() }
    }
}

fn query(url: &Url, key: &str) -> Option<String> {
    url.query_pairs().find(|(k, _)| k == key).map(|(_, v)| v.into_owned())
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

fn about_page() -> String {
    let body = format!(
        r#"<main><h1>Sobre o Arara</h1><dl>
<dt>Versão</dt><dd>{}</dd>
<dt>Motor</dt><dd>Servo 0.8 (Stylo, WebRender, SpiderMonkey)</dd>
<dt>Plataforma</dt><dd>{} / {}</dd>
<dt>Licença</dt><dd>MPL-2.0</dd>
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_html() {
        assert_eq!(escape(r#"<a href="x">'&'</a>"#), "&lt;a href=&quot;x&quot;&gt;&#39;&amp;&#39;&lt;/a&gt;");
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
