//! Inspetor embutido (`arara://inspect/`, F12): elementos, console e rede da
//! aba inspecionada, sem precisar de outro programa.
//!
//! - **Console:** mensagens da página (`show_console_message`).
//! - **Rede:** cada requisição que passa pelo interceptador (endereço, tipo e
//!   se o AraraShield bloqueou). Uma navegação nova limpa os registros, como
//!   no DevTools com "preservar log" desligado.
//! - **Elementos:** um script lê a árvore do DOM (com limites de profundidade
//!   e tamanho) e o layout calculado de cada elemento (`display`, tamanho,
//!   visibilidade) e devolve JSON; aqui ele vira HTML. Elementos escondidos
//!   ou sem tamanho aparecem destacados.
//!
//! Tudo fica só na memória e vale para a aba escolhida ao abrir o inspetor.
//! O depurador completo (passo a passo, estilos editáveis) continua pelo
//! protocolo remoto (`arara://devtools`).

use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;

use servo::{ConsoleLogLevel, WebViewId};

/// Mensagens e requisições guardadas por aba.
const MAX_ENTRIES: usize = 500;
/// Abas com registros guardados (as mais antigas saem).
const MAX_WEBVIEWS: usize = 32;

/// Lê a árvore do DOM da página. Limites: 14 níveis, 300 filhos por nó,
/// 6.000 nós, 200 caracteres por texto/atributo.
pub const DOM_SNAPSHOT_JS: &str = r#"(function () {
  var budget = 6000;
  function cut(s) { s = String(s); return s.length > 200 ? s.slice(0, 200) + "…" : s; }
  function walk(n, depth) {
    if (budget-- <= 0) return null;
    if (n.nodeType === 3) {
      var t = n.nodeValue.replace(/\s+/g, " ").trim();
      return t ? { x: cut(t) } : null;
    }
    if (n.nodeType === 8) return { m: cut(n.nodeValue) };
    if (n.nodeType !== 1) return null;
    var out = { t: n.localName, a: [], c: [] };
    // Layout calculado: display, tamanho e se está invisível.
    try {
      var cs = getComputedStyle(n), r = n.getBoundingClientRect();
      out.s = [cs.display, Math.round(r.width), Math.round(r.height),
               cs.visibility === "hidden" || cs.opacity === "0" ? 1 : 0];
    } catch (e) {}
    for (var i = 0; i < n.attributes.length; i++) {
      out.a.push([n.attributes[i].name, cut(n.attributes[i].value)]);
    }
    if (depth >= 14) { out.more = n.childNodes.length; return out; }
    var kids = n.childNodes, max = Math.min(kids.length, 300);
    for (var j = 0; j < max; j++) {
      var c = walk(kids[j], depth + 1);
      if (c) out.c.push(c);
    }
    if (kids.length > max) out.more = kids.length - max;
    return out;
  }
  return JSON.stringify(walk(document.documentElement, 0));
})()"#;

#[derive(Clone, Debug, PartialEq)]
pub struct ConsoleEntry {
    pub level: &'static str,
    pub message: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RequestEntry {
    pub url: String,
    pub kind: String,
    pub blocked: bool,
}

#[derive(Default)]
struct Log {
    console: VecDeque<ConsoleEntry>,
    requests: VecDeque<RequestEntry>,
}

#[derive(Default)]
struct Data {
    logs: HashMap<WebViewId, Log>,
    /// Ordem de uso, para descartar as abas mais antigas.
    order: VecDeque<WebViewId>,
    target: Option<WebViewId>,
    target_url: String,
    dom: Option<String>,
}

#[derive(Default)]
pub struct Inspector {
    data: Mutex<Data>,
}

pub fn level_name(level: ConsoleLogLevel) -> &'static str {
    match level {
        ConsoleLogLevel::Error => "erro",
        ConsoleLogLevel::Warn => "aviso",
        ConsoleLogLevel::Info => "info",
        ConsoleLogLevel::Debug | ConsoleLogLevel::Trace => "debug",
        ConsoleLogLevel::Log | ConsoleLogLevel::Dir | ConsoleLogLevel::Table => "log",
    }
}

fn push<T>(q: &mut VecDeque<T>, item: T) {
    if q.len() >= MAX_ENTRIES {
        q.pop_front();
    }
    q.push_back(item);
}

impl Data {
    fn log(&mut self, id: WebViewId) -> &mut Log {
        if !self.logs.contains_key(&id) {
            if self.logs.len() >= MAX_WEBVIEWS
                && let Some(old) = self.order.iter().copied().find(|w| Some(*w) != self.target)
            {
                self.logs.remove(&old);
                self.order.retain(|w| *w != old);
            }
            self.order.push_back(id);
        }
        self.logs.entry(id).or_default()
    }
}

impl Inspector {
    pub fn console(&self, id: WebViewId, level: ConsoleLogLevel, message: &str) {
        let Ok(mut d) = self.data.lock() else { return };
        let message: String = message.chars().take(2000).collect();
        push(
            &mut d.log(id).console,
            ConsoleEntry {
                level: level_name(level),
                message,
            },
        );
    }

    pub fn request(&self, id: WebViewId, url: &str, kind: &str, blocked: bool, main_frame: bool) {
        let Ok(mut d) = self.data.lock() else { return };
        let log = d.log(id);
        if main_frame && kind == "Document" {
            // Navegação nova: começa do zero.
            log.console.clear();
            log.requests.clear();
        }
        let url = if url.starts_with("data:") {
            format!("{}…", url.chars().take(60).collect::<String>())
        } else {
            url.chars().take(500).collect()
        };
        push(
            &mut log.requests,
            RequestEntry {
                url,
                kind: kind.to_owned(),
                blocked,
            },
        );
    }

    pub fn closed(&self, id: WebViewId) {
        let Ok(mut d) = self.data.lock() else { return };
        d.logs.remove(&id);
        d.order.retain(|w| *w != id);
    }

    /// Aba a inspecionar; descarta a árvore anterior.
    pub fn set_target(&self, id: WebViewId, url: String) {
        let Ok(mut d) = self.data.lock() else { return };
        d.target = Some(id);
        d.target_url = url;
        d.dom = None;
    }

    pub fn target(&self) -> Option<WebViewId> {
        self.data.lock().ok().and_then(|d| d.target)
    }

    pub fn set_dom(&self, json: String) {
        if let Ok(mut d) = self.data.lock() {
            d.dom = Some(json);
        }
    }

    /// Página do inspetor. `refresh_link` atualiza a árvore (leva o token).
    pub fn page(&self, refresh_link: &str) -> String {
        let Ok(d) = self.data.lock() else {
            return String::new();
        };
        let Some(target) = d.target else {
            return r#"<main><h1>Inspetor</h1><p>Abra uma página e pressione F12 (ou Cmd/Ctrl+Alt+I) para inspecioná-la.</p></main>"#.to_owned();
        };
        let empty = Log::default();
        let log = d.logs.get(&target).unwrap_or(&empty);
        let dom = match &d.dom {
            Some(json) => render_dom(json),
            None => "<p class=hint>Lendo a página…</p>".to_owned(),
        };
        let console: String = if log.console.is_empty() {
            "<p class=hint>Nenhuma mensagem.</p>".to_owned()
        } else {
            log.console
                .iter()
                .map(|e| {
                    format!(
                        r#"<div class="c {0}"><b>{0}</b> {1}</div>"#,
                        e.level,
                        escape(&e.message)
                    )
                })
                .collect()
        };
        let blocked = log.requests.iter().filter(|r| r.blocked).count();
        let requests: String = log
            .requests
            .iter()
            .map(|r| {
                format!(
                    r#"<tr class="{}"><td>{}</td><td>{}</td><td>{}</td></tr>"#,
                    if r.blocked { "blk" } else { "" },
                    escape(&r.kind),
                    if r.blocked { "bloqueada" } else { "ok" },
                    escape(&r.url)
                )
            })
            .collect();
        format!(
            r#"<main class="inspect"><h1>Inspetor</h1><p class=hint>{url} · <a href="{refresh}">Atualizar</a> · <a href="arara://devtools/">Depuração remota (Firefox)</a></p>
<details open><summary>Elementos</summary><div class=dom>{dom}</div></details>
<details open><summary>Console ({nc})</summary><div class=console>{console}</div></details>
<details open><summary>Rede ({nr}, {blocked} bloqueadas)</summary><table class=net><tr><th>Tipo</th><th>Estado</th><th>Endereço</th></tr>{requests}</table></details></main>"#,
            url = escape(&d.target_url),
            refresh = escape(refresh_link),
            nc = log.console.len(),
            nr = log.requests.len(),
        )
    }
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// Árvore do DOM (JSON de `DOM_SNAPSHOT_JS`) como HTML recolhível.
pub fn render_dom(json: &str) -> String {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(json) else {
        return "<p class=hint>Não foi possível ler a página.</p>".to_owned();
    };
    let mut out = String::new();
    node(&value, 0, &mut out);
    out
}

fn node(v: &serde_json::Value, depth: usize, out: &mut String) {
    use serde_json::Value;
    if let Some(text) = v.get("x").and_then(Value::as_str) {
        out.push_str(&format!(r#"<div class=txt>"{}"</div>"#, escape(text)));
        return;
    }
    if let Some(text) = v.get("m").and_then(Value::as_str) {
        out.push_str(&format!(
            r#"<div class=cmt>&lt;!-- {} --&gt;</div>"#,
            escape(text)
        ));
        return;
    }
    let Some(tag) = v.get("t").and_then(Value::as_str) else {
        return;
    };
    let attrs: String = v
        .get("a")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|pair| {
                    let k = pair.get(0)?.as_str()?;
                    let val = pair.get(1)?.as_str()?;
                    Some(format!(
                        r#" <span class=an>{}</span>=<span class=av>"{}"</span>"#,
                        escape(k),
                        escape(val)
                    ))
                })
                .collect()
        })
        .unwrap_or_default();
    let layout = v
        .get("s")
        .and_then(Value::as_array)
        .and_then(|s| {
            let display = s.first()?.as_str()?;
            let (w, h) = (s.get(1)?.as_i64()?, s.get(2)?.as_i64()?);
            let hidden = s.get(3).and_then(Value::as_i64) == Some(1);
            let warn = display == "none" || hidden || w == 0 || h == 0;
            Some(format!(
                r#" <span class="ly{}">{} {w}×{h}{}</span>"#,
                if warn { " off" } else { "" },
                escape(display),
                if hidden { " invisível" } else { "" }
            ))
        })
        .unwrap_or_default();
    let open = format!(
        "<span class=tg>&lt;{}</span>{attrs}<span class=tg>&gt;</span>{layout}",
        escape(tag)
    );
    let children = v
        .get("c")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let more = v.get("more").and_then(Value::as_u64).unwrap_or(0);
    if children.is_empty() && more == 0 {
        out.push_str(&format!("<div class=el>{open}</div>"));
        return;
    }
    // Os primeiros níveis abertos, o resto recolhido.
    out.push_str(&format!(
        "<details{}><summary>{open}</summary><div class=kids>",
        if depth < 3 { " open" } else { "" }
    ));
    for c in children {
        node(c, depth + 1, out);
    }
    if more > 0 {
        out.push_str(&format!("<div class=hint>… mais {more} nó(s)</div>"));
    }
    out.push_str("</div></details>");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_dom_tree_escaped() {
        let json = r#"{"t":"html","a":[],"c":[{"t":"body","a":[["class","x\"<"]],"c":[
            {"x":"oi <b>"},{"m":"nota"},{"t":"br","a":[],"c":[]}],"more":2}]}"#;
        let html = render_dom(json);
        assert!(html.contains("&lt;html"));
        assert!(html.contains(r#"<span class=av>"x&quot;&lt;"</span>"#));
        assert!(html.contains(r#""oi &lt;b&gt;""#));
        assert!(html.contains("&lt;!-- nota --&gt;"));
        assert!(html.contains("mais 2 nó(s)"));
        assert!(!html.contains("<b>"));
        assert!(render_dom("não é json").contains("Não foi possível"));
        // Layout calculado: elementos escondidos ou sem tamanho são destacados.
        let html = render_dom(r#"{"t":"div","a":[],"c":[],"s":["none",0,0,0]}"#);
        assert!(html.contains(r#"<span class="ly off">none 0×0</span>"#), "{html}");
        let html = render_dom(r#"{"t":"p","a":[],"c":[],"s":["block",300,20,1]}"#);
        assert!(html.contains("block 300×20 invisível"), "{html}");
        let html = render_dom(r#"{"t":"p","a":[],"c":[],"s":["block",300,20,0]}"#);
        assert!(html.contains(r#"<span class="ly">block 300×20</span>"#), "{html}");
    }

    #[test]
    fn console_levels_have_names() {
        assert_eq!(level_name(ConsoleLogLevel::Error), "erro");
        assert_eq!(level_name(ConsoleLogLevel::Warn), "aviso");
        assert_eq!(level_name(ConsoleLogLevel::Table), "log");
    }

    #[test]
    fn page_without_target_explains_f12() {
        assert!(
            Inspector::default()
                .page("arara://inspect/refresh")
                .contains("F12")
        );
    }
}
