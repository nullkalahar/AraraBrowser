//! Proteção contra rastreamento e anúncios.
//!
//! Usa o motor `adblock` (o mesmo do Brave), que entende a sintaxe das listas
//! EasyList, EasyPrivacy e uBlock Origin. O navegador traz uma lista base
//! embutida (funciona offline desde a primeira execução) e carrega listas
//! completas do diretório do perfil, atualizadas em segundo plano.

pub mod lists;

use std::path::Path;

use adblock::Engine;
use adblock::lists::{FilterSet, ParseOptions};
use adblock::request::Request;
use url::Url;

/// Lista base embutida: grandes redes de rastreamento e anúncios.
/// Escrita para o Arara; listas completas são carregadas do perfil.
pub const BUILTIN_RULES: &str = include_str!("builtin.txt");

/// Tipo do recurso, no vocabulário das listas de filtros.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResourceType {
    Document,
    SubDocument,
    Script,
    Stylesheet,
    Image,
    Font,
    Media,
    Xhr,
    WebSocket,
    Ping,
    Other,
}

impl ResourceType {
    fn as_filter_type(self) -> &'static str {
        match self {
            ResourceType::Document => "document",
            ResourceType::SubDocument => "sub_frame",
            ResourceType::Script => "script",
            ResourceType::Stylesheet => "stylesheet",
            ResourceType::Image => "image",
            ResourceType::Font => "font",
            ResourceType::Media => "media",
            ResourceType::Xhr => "xmlhttprequest",
            ResourceType::WebSocket => "websocket",
            ResourceType::Ping => "ping",
            ResourceType::Other => "other",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Decision {
    Allow,
    /// Bloquear; contém a regra que casou (para o painel de proteção).
    Block { rule: Option<String> },
    /// Redirecionar para outra URL (ex.: remoção de parâmetros de rastreio).
    Redirect(Url),
}

/// Parâmetros de URL usados só para rastreamento; removidos em navegações.
const TRACKING_PARAMS: &[&str] = &[
    "utm_source", "utm_medium", "utm_campaign", "utm_term", "utm_content", "utm_id",
    "gclid", "dclid", "gbraid", "wbraid", "fbclid", "msclkid", "mc_eid", "mc_cid",
    "igshid", "yclid", "_hsenc", "_hsmi", "twclid", "ttclid", "li_fat_id",
];

/// Garante em tempo de compilação que o bloqueador pode ir entre threads.
const _: fn() = || {
    fn assert_send<T: Send>() {}
    assert_send::<Shield>();
};

pub struct Shield {
    engine: Engine,
    enabled: bool,
    /// Sites (eTLD+1) onde o usuário desligou a proteção.
    disabled_sites: std::collections::HashSet<String>,
    rule_count: usize,
}

impl Shield {
    /// Só a lista embutida: instantâneo, usado enquanto as listas completas carregam.
    pub fn builtin() -> Self {
        Self::from_lists([BUILTIN_RULES])
    }

    /// Cria o bloqueador com a lista embutida mais as listas `.txt` em `lists_dir`.
    pub fn new(lists_dir: Option<&Path>) -> Self {
        let mut lists = vec![BUILTIN_RULES.to_owned()];
        if let Some(dir) = lists_dir {
            if let Ok(entries) = std::fs::read_dir(dir) {
                let mut paths: Vec<_> = entries
                    .flatten()
                    .map(|e| e.path())
                    .filter(|p| p.extension().is_some_and(|e| e == "txt"))
                    .collect();
                paths.sort();
                for path in paths {
                    if let Ok(text) = std::fs::read_to_string(&path) {
                        lists.push(text);
                    }
                }
            }
        }
        Self::from_lists(lists.iter().map(String::as_str))
    }

    pub fn from_lists<'a>(lists: impl IntoIterator<Item = &'a str>) -> Self {
        let mut set = FilterSet::new(false);
        let mut rule_count = 0;
        for list in lists {
            rule_count += list
                .lines()
                .filter(|l| {
                    let l = l.trim();
                    !l.is_empty() && !l.starts_with('!') && !l.starts_with('[')
                })
                .count();
            set.add_filter_list(list.to_owned(), ParseOptions::default());
        }
        Shield {
            engine: Engine::new_with_filter_set(set),
            enabled: true,
            disabled_sites: Default::default(),
            rule_count,
        }
    }

    pub fn rule_count(&self) -> usize {
        self.rule_count
    }

    pub fn enabled(&self) -> bool {
        self.enabled
    }

    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
    }

    /// Liga/desliga a proteção para o site da página (botão do escudo).
    pub fn set_site_enabled(&mut self, page: &Url, enabled: bool) {
        let Some(site) = page_site(page) else { return };
        if enabled {
            self.disabled_sites.remove(&site);
        } else {
            self.disabled_sites.insert(site);
        }
    }

    /// Sites (eTLD+1) com a proteção desligada, para persistir nas configurações.
    pub fn disabled_sites(&self) -> Vec<String> {
        let mut sites: Vec<_> = self.disabled_sites.iter().cloned().collect();
        sites.sort();
        sites
    }

    pub fn set_disabled_sites(&mut self, sites: impl IntoIterator<Item = String>) {
        self.disabled_sites = sites.into_iter().collect();
    }

    pub fn site_enabled(&self, page: &Url) -> bool {
        page_site(page).is_none_or(|s| !self.disabled_sites.contains(&s))
    }

    /// Decide o destino de uma requisição GET feita por `source` (a página).
    pub fn check(&self, url: &Url, source: Option<&Url>, kind: ResourceType) -> Decision {
        self.check_with_method(url, source, kind, "GET")
    }

    /// Como [`Self::check`], com o método HTTP (regras `$method=` das listas).
    pub fn check_with_method(
        &self,
        url: &Url,
        source: Option<&Url>,
        kind: ResourceType,
        method: &str,
    ) -> Decision {
        if !self.enabled || !matches!(url.scheme(), "http" | "https" | "ws" | "wss") {
            return Decision::Allow;
        }
        if source.is_some_and(|s| !self.site_enabled(s)) {
            return Decision::Allow;
        }

        // Navegações de topo nunca são bloqueadas (o usuário pediu a página),
        // mas perdem os parâmetros de rastreamento.
        if kind == ResourceType::Document {
            return match strip_tracking_params(url) {
                Some(clean) => Decision::Redirect(clean),
                None => Decision::Allow,
            };
        }

        let source_str = source.map(Url::as_str).unwrap_or("");
        let Ok(request) = Request::new(url.as_str(), source_str, kind.as_filter_type(), method) else {
            return Decision::Allow;
        };
        let result = self.engine.check_network_request(&request);
        if result.should_block() {
            return Decision::Block { rule: result.filter.map(|f| format!("{f:?}")) };
        }
        if let Some(rewritten) = result.rewritten_url.and_then(|u| Url::parse(&u).ok()) {
            return Decision::Redirect(rewritten);
        }
        Decision::Allow
    }
}

fn page_site(page: &Url) -> Option<String> {
    let host = page.host_str()?;
    Some(arara_net::registrable_domain(host).unwrap_or_else(|| host.to_owned()))
}

/// Remove parâmetros de rastreamento. `None` se não havia nada a remover.
pub fn strip_tracking_params(url: &Url) -> Option<Url> {
    url.query()?;
    let mut removed = false;
    let kept: Vec<(String, String)> = url
        .query_pairs()
        .filter(|(k, _)| {
            let tracking = TRACKING_PARAMS.contains(&k.as_ref());
            removed |= tracking;
            !tracking
        })
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();
    if !removed {
        return None;
    }
    let mut clean = url.clone();
    if kept.is_empty() {
        clean.set_query(None);
    } else {
        clean.query_pairs_mut().clear().extend_pairs(kept);
    }
    Some(clean)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u(s: &str) -> Url {
        Url::parse(s).unwrap()
    }

    #[test]
    fn builtin_blocks_third_party_trackers() {
        let shield = Shield::new(None);
        assert!(shield.rule_count() > 20);
        let page = u("https://noticias.exemplo.com.br/");
        let decision = shield.check(
            &u("https://www.google-analytics.com/analytics.js"),
            Some(&page),
            ResourceType::Script,
        );
        assert!(matches!(decision, Decision::Block { .. }), "{decision:?}");
        assert_eq!(
            shield.check(&u("https://cdn.exemplo.com.br/app.js"), Some(&page), ResourceType::Script),
            Decision::Allow
        );
    }

    #[test]
    fn custom_lists_and_exceptions() {
        let shield = Shield::from_lists(["||ads.test^\n@@||ads.test/ok.js"]);
        let page = u("https://site.com/");
        assert!(matches!(
            shield.check(&u("https://ads.test/banner.png"), Some(&page), ResourceType::Image),
            Decision::Block { .. }
        ));
        assert_eq!(
            shield.check(&u("https://ads.test/ok.js"), Some(&page), ResourceType::Script),
            Decision::Allow
        );
    }

    #[test]
    fn per_site_toggle() {
        let mut shield = Shield::from_lists(["||ads.test^"]);
        let page = u("https://www.loja.com.br/produto");
        shield.set_site_enabled(&page, false);
        // Desligar vale para o site inteiro (eTLD+1).
        let other_page = u("https://m.loja.com.br/");
        assert_eq!(
            shield.check(&u("https://ads.test/x.js"), Some(&other_page), ResourceType::Script),
            Decision::Allow
        );
        shield.set_site_enabled(&page, true);
        assert!(matches!(
            shield.check(&u("https://ads.test/x.js"), Some(&page), ResourceType::Script),
            Decision::Block { .. }
        ));
    }

    #[test]
    fn documents_are_cleaned_not_blocked() {
        let shield = Shield::from_lists(["||ads.test^"]);
        assert_eq!(
            shield.check(&u("https://ads.test/"), None, ResourceType::Document),
            Decision::Allow
        );
        assert_eq!(
            shield.check(&u("https://loja.com/p?id=7&utm_source=x&fbclid=y"), None, ResourceType::Document),
            Decision::Redirect(u("https://loja.com/p?id=7"))
        );
    }

    #[test]
    fn strip_params() {
        assert_eq!(strip_tracking_params(&u("https://a.com/?gclid=1")), Some(u("https://a.com/")));
        assert_eq!(strip_tracking_params(&u("https://a.com/?q=1")), None);
        assert_eq!(strip_tracking_params(&u("https://a.com/")), None);
    }

    #[test]
    fn disabled_allows_everything() {
        let mut shield = Shield::from_lists(["||ads.test^"]);
        shield.set_enabled(false);
        assert_eq!(
            shield.check(&u("https://ads.test/x.js"), None, ResourceType::Script),
            Decision::Allow
        );
    }
}
