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
//! - **Estilos computados:** clicar na tag de um elemento o seleciona; outro
//!   script devolve todas as propriedades de `getComputedStyle` e a caixa
//!   (margem, borda, preenchimento, conteúdo). O elemento é achado pela
//!   posição em `getElementsByTagName("*")`, a mesma ordem da árvore.
//!
//! Tudo fica só na memória e vale para a aba escolhida ao abrir o inspetor.
//! O depurador completo (passo a passo, estilos editáveis) continua pelo
//! protocolo remoto (`arara://devtools`).

use crate::i18n::{t, tf};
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
  var all = document.getElementsByTagName("*"), index = new Map();
  for (var k = 0; k < all.length; k++) index.set(all[k], k);
  function cut(s) { s = String(s); return s.length > 200 ? s.slice(0, 200) + "…" : s; }
  function walk(n, depth) {
    if (budget-- <= 0) return null;
    if (n.nodeType === 3) {
      var t = n.nodeValue.replace(/\s+/g, " ").trim();
      return t ? { x: cut(t) } : null;
    }
    if (n.nodeType === 8) return { m: cut(n.nodeValue) };
    if (n.nodeType !== 1) return null;
    var out = { t: n.localName, i: index.get(n), a: [], c: [] };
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

/// Estilo computado do elemento de índice `n` em `getElementsByTagName("*")`.
/// Devolve `{t, id, cls, p: [[nome, valor]…], b: {m, b, p: [t,r,b,l], w, h}}`.
pub fn style_js(n: u32) -> String {
    format!(
        r#"(function (n) {{
  var e = document.getElementsByTagName("*")[n];
  if (!e) return null;
  var cs = getComputedStyle(e), props = [];
  if (cs.length > 0) {{
    for (var i = 0; i < cs.length; i++) props.push(cs[i]);
  }} else {{
    props = {FALLBACK_PROPS};
  }}
  props.sort();
  var p = [];
  for (var j = 0; j < props.length; j++) {{
    var v = cs.getPropertyValue(props[j]);
    if (v !== "") p.push([props[j], String(v).slice(0, 300)]);
  }}
  function four(pre, post) {{
    return ["top", "right", "bottom", "left"].map(function (s) {{
      return cs.getPropertyValue(pre + s + post);
    }});
  }}
  var r = e.getBoundingClientRect();
  return JSON.stringify({{
    t: e.localName, id: e.id || "", cls: typeof e.className === "string" ? e.className : "",
    p: p,
    b: {{ m: four("margin-", ""), b: four("border-", "-width"), p: four("padding-", ""),
          w: Math.round(r.width), h: Math.round(r.height) }}
  }});
}})({n})"#
    )
}

/// Propriedades lidas quando o motor não enumera o estilo computado.
const FALLBACK_PROPS: &str = r#"["display","position","top","right","bottom","left","z-index","float","clear","box-sizing","width","height","min-width","min-height","max-width","max-height","margin-top","margin-right","margin-bottom","margin-left","padding-top","padding-right","padding-bottom","padding-left","border-top-width","border-right-width","border-bottom-width","border-left-width","border-top-style","border-top-color","border-radius","overflow-x","overflow-y","visibility","opacity","color","background-color","background-image","font-family","font-size","font-weight","font-style","line-height","letter-spacing","text-align","text-decoration-line","text-transform","white-space","vertical-align","flex-direction","flex-wrap","flex-grow","flex-shrink","flex-basis","justify-content","align-items","align-self","gap","grid-template-columns","grid-template-rows","transform","transition-property","cursor","pointer-events","content"]"#;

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
    /// Elemento selecionado (índice) e o JSON do estilo computado dele.
    selected: Option<u32>,
    style: Option<String>,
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

    /// Mensagens de erro do console da aba (relatório "Site não funciona").
    pub fn errors(&self, id: WebViewId) -> Vec<String> {
        let Ok(d) = self.data.lock() else {
            return Vec::new();
        };
        d.logs
            .get(&id)
            .map(|log| {
                log.console
                    .iter()
                    .filter(|e| e.level == level_name(ConsoleLogLevel::Error))
                    .map(|e| e.message.clone())
                    .collect()
            })
            .unwrap_or_default()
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
        d.selected = None;
        d.style = None;
    }

    /// Seleciona um elemento da árvore; o estilo chega depois por `set_style`.
    pub fn select(&self, node: u32) {
        let Ok(mut d) = self.data.lock() else { return };
        d.selected = Some(node);
        d.style = None;
    }

    pub fn selected(&self) -> Option<u32> {
        self.data.lock().ok().and_then(|d| d.selected)
    }

    pub fn set_style(&self, json: String) {
        if let Ok(mut d) = self.data.lock() {
            d.style = Some(json);
        }
    }

    pub fn target(&self) -> Option<WebViewId> {
        self.data.lock().ok().and_then(|d| d.target)
    }

    pub fn set_dom(&self, json: String) {
        if let Ok(mut d) = self.data.lock() {
            d.dom = Some(json);
        }
    }

    /// Página do inspetor. `refresh_link` atualiza a árvore e `style_link`
    /// (terminado em `n=`) seleciona um elemento; ambos levam o token.
    pub fn page(&self, refresh_link: &str, style_link: &str) -> String {
        let Ok(d) = self.data.lock() else {
            return String::new();
        };
        let Some(target) = d.target else {
            return format!(
                "<main><h1>{}</h1><p>{}</p></main>",
                t("inspect.title"),
                t("inspect.no_target")
            );
        };
        let empty = Log::default();
        let log = d.logs.get(&target).unwrap_or(&empty);
        let dom = match &d.dom {
            Some(json) => render_dom(json, style_link, d.selected),
            None => format!("<p class=hint>{}</p>", t("common.reading_page")),
        };
        let console: String = if log.console.is_empty() {
            format!("<p class=hint>{}</p>", t("inspect.no_messages"))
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
        let style = match (d.selected, &d.style) {
            (None, _) => String::new(),
            (Some(_), None) => format!(
                "<details open id=estilos><summary>{}</summary><p class=hint>{}</p></details>",
                t("inspect.computed"),
                t("common.reading_style")
            ),
            (Some(_), Some(json)) => render_style(json),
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
                    if r.blocked { t("inspect.blocked") } else { "ok" },
                    escape(&r.url)
                )
            })
            .collect();
        format!(
            r#"<main class="inspect"><h1>{title}</h1><p class=hint>{url} · <a href="{refresh}">{refresh_l}</a> · <a href="arara://devtools/">{remote}</a></p>
<details open><summary>{elements}</summary><p class=hint>{elements_hint}</p><div class=dom>{dom}</div></details>
{style}
<details open><summary>Console ({nc})</summary><div class=console>{console}</div></details>
<details open><summary>{network}</summary><table class=net><tr><th>{type_l}</th><th>{state_l}</th><th>{address_l}</th></tr>{requests}</table></details></main>"#,
            title = t("inspect.title"),
            refresh_l = t("inspect.refresh"),
            remote = t("inspect.remote"),
            elements = t("inspect.elements"),
            elements_hint = t("inspect.elements_hint"),
            network = tf(
                "inspect.network",
                &[&log.requests.len().to_string(), &blocked.to_string()]
            ),
            type_l = t("inspect.type"),
            state_l = t("inspect.state"),
            address_l = t("inspect.address"),
            url = escape(&d.target_url),
            refresh = escape(refresh_link),
            nc = log.console.len(),
        )
    }
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// Estilo computado (JSON de `style_js`): caixa e tabela de propriedades.
pub fn render_style(json: &str) -> String {
    use serde_json::Value;
    let head = format!(
        "<details open id=estilos><summary>{}</summary>",
        t("inspect.computed")
    );
    let Some(v) = serde_json::from_str::<Value>(json).ok().filter(Value::is_object) else {
        return format!("{head}<p class=hint>{}</p></details>", t("inspect.gone"));
    };
    let text = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("");
    let mut name = format!("&lt;{}&gt;", escape(text("t")));
    if !text("id").is_empty() {
        name.push_str(&format!("#{}", escape(text("id"))));
    }
    for c in text("cls").split_whitespace().take(6) {
        name.push_str(&format!(".{}", escape(c)));
    }
    let four = |k: &str| -> String {
        v.get("b")
            .and_then(|b| b.get(k))
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .map(|x| escape(x.as_str().unwrap_or("?")))
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .unwrap_or_default()
    };
    let dim = |k: &str| {
        v.get("b")
            .and_then(|b| b.get(k))
            .and_then(Value::as_i64)
            .unwrap_or(0)
    };
    let rows: String = v
        .get("p")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|pair| {
                    Some(format!(
                        "<tr><td>{}</td><td>{}</td></tr>",
                        escape(pair.get(0)?.as_str()?),
                        escape(pair.get(1)?.as_str()?)
                    ))
                })
                .collect()
        })
        .unwrap_or_default();
    let count = v.get("p").and_then(Value::as_array).map_or(0, Vec::len);
    format!(
        r#"{head}<p class=sel>{name}</p>
<table class=box><tr><th>{margin}</th><td>{m}</td></tr><tr><th>{border}</th><td>{b}</td></tr><tr><th>{padding}</th><td>{p}</td></tr><tr><th>{boxl}</th><td>{w}×{h}</td></tr></table>
<table class=css><tr><th>{property} ({count})</th><th>{value}</th></tr>{rows}</table></details>"#,
        margin = t("inspect.margin"),
        border = t("inspect.border"),
        padding = t("inspect.padding"),
        boxl = t("inspect.box"),
        property = t("inspect.property"),
        value = t("inspect.value"),
        m = four("m"),
        b = four("b"),
        p = four("p"),
        w = dim("w"),
        h = dim("h"),
    )
}

/// Árvore do DOM (JSON de `DOM_SNAPSHOT_JS`) como HTML recolhível. Com
/// `style_link` não vazio, cada tag vira link para selecionar o elemento.
pub fn render_dom(json: &str, style_link: &str, selected: Option<u32>) -> String {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(json) else {
        return format!("<p class=hint>{}</p>", t("inspect.unreadable"));
    };
    let mut out = String::new();
    let ctx = Ctx { style_link, selected };
    node(&value, 0, &ctx, &mut out);
    out
}

struct Ctx<'a> {
    style_link: &'a str,
    selected: Option<u32>,
}

fn node(v: &serde_json::Value, depth: usize, ctx: &Ctx, out: &mut String) {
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
    let index = v
        .get("i")
        .and_then(Value::as_u64)
        .and_then(|i| u32::try_from(i).ok());
    let tag_html = match index {
        Some(i) if !ctx.style_link.is_empty() => format!(
            r#"<a class="tg{}" href="{}{i}">&lt;{}</a>"#,
            if ctx.selected == Some(i) { " sel" } else { "" },
            escape(ctx.style_link),
            escape(tag)
        ),
        _ => format!("<span class=tg>&lt;{}</span>", escape(tag)),
    };
    let open = format!("{tag_html}{attrs}<span class=tg>&gt;</span>{layout}");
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
        node(c, depth + 1, ctx, out);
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
        let html = render_dom(json, "", None);
        assert!(html.contains("&lt;html"));
        assert!(html.contains(r#"<span class=av>"x&quot;&lt;"</span>"#));
        assert!(html.contains(r#""oi &lt;b&gt;""#));
        assert!(html.contains("&lt;!-- nota --&gt;"));
        assert!(html.contains("mais 2 nó(s)"));
        assert!(!html.contains("<b>"));
        assert!(render_dom("não é json", "", None).contains(crate::i18n::t("inspect.unreadable")));
        // Layout calculado: elementos escondidos ou sem tamanho são destacados.
        let html = render_dom(r#"{"t":"div","a":[],"c":[],"s":["none",0,0,0]}"#, "", None);
        assert!(html.contains(r#"<span class="ly off">none 0×0</span>"#), "{html}");
        let html = render_dom(r#"{"t":"p","a":[],"c":[],"s":["block",300,20,1]}"#, "", None);
        assert!(html.contains("block 300×20 invisível"), "{html}");
        let html = render_dom(r#"{"t":"p","a":[],"c":[],"s":["block",300,20,0]}"#, "", None);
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
                .page("arara://inspect/refresh", "arara://inspect/style?n=")
                .contains("F12")
        );
    }

    #[test]
    fn tags_link_to_style_and_mark_selection() {
        let json = r#"{"t":"html","i":0,"a":[],"c":[{"t":"body","i":2,"a":[],"c":[]}]}"#;
        let html = render_dom(json, "arara://inspect/style?t=x&n=", Some(2));
        assert!(
            html.contains(r#"href="arara://inspect/style?t=x&amp;n=0""#),
            "{html}"
        );
        assert!(
            html.contains(r#"class="tg sel" href="arara://inspect/style?t=x&amp;n=2""#),
            "{html}"
        );
    }

    #[test]
    fn renders_computed_style_escaped() {
        let json = r#"{"t":"h1","id":"t<","cls":"a b","p":[["color","rgb(0, 0, 0)"],["content","\"<x>\""]],
            "b":{"m":["1px","2px","3px","4px"],"b":["0px","0px","0px","0px"],"p":["5px","5px","5px","5px"],"w":100,"h":20}}"#;
        let html = render_style(json);
        assert!(html.contains("&lt;h1&gt;#t&lt;.a.b"), "{html}");
        assert!(html.contains("<td>color</td><td>rgb(0, 0, 0)</td>"));
        assert!(html.contains("&quot;&lt;x&gt;&quot;"));
        assert!(html.contains("1px 2px 3px 4px"));
        assert!(html.contains("100×20"));
        assert!(render_style("null").contains("não existe mais"));
    }

    #[test]
    fn style_script_targets_requested_index() {
        let js = style_js(42);
        assert!(js.trim_end().ends_with("})(42)"));
        assert!(js.contains("\"display\"") || js.contains(r#""display""#));
    }
}
