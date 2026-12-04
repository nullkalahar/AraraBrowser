//! Decide se o texto digitado é um endereço ou uma busca, do jeito que o
//! usuário espera (mesmas heurísticas do Chrome/Firefox, simplificadas):
//!
//! | Entrada                 | Resultado                              |
//! |-------------------------|----------------------------------------|
//! | `exemplo.com.br`        | `https://exemplo.com.br/`              |
//! | `localhost:8080/x`      | `http://localhost:8080/x`              |
//! | `192.168.0.1`           | `http://192.168.0.1/`                  |
//! | `arara://history`       | página interna                         |
//! | `como fazer pão`        | busca                                  |
//! | `rust.lang`             | busca (`lang` não é sufixo público)    |
//! | `? exemplo.com`         | busca forçada                          |

use serde::{Deserialize, Serialize};
use url::Url;

/// Esquemas que o usuário pode digitar diretamente.
const ALLOWED_SCHEMES: &[&str] = &["http", "https", "file", "about", "data", "arara", "view-source"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OmniboxInput {
    Url(Url),
    Search(Url),
}

impl OmniboxInput {
    pub fn url(&self) -> &Url {
        match self {
            OmniboxInput::Url(u) | OmniboxInput::Search(u) => u,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchEngine {
    pub name: String,
    pub keyword: String,
    /// Modelo com `{searchTerms}`, como no OpenSearch.
    pub template: String,
    pub suggest_template: Option<String>,
}

impl SearchEngine {
    pub fn duckduckgo() -> Self {
        SearchEngine {
            name: "DuckDuckGo".into(),
            keyword: "ddg".into(),
            template: "https://duckduckgo.com/?q={searchTerms}".into(),
            suggest_template: Some("https://duckduckgo.com/ac/?q={searchTerms}&type=list".into()),
        }
    }

    pub fn google() -> Self {
        SearchEngine {
            name: "Google".into(),
            keyword: "g".into(),
            template: "https://www.google.com/search?q={searchTerms}".into(),
            suggest_template: Some(
                "https://suggestqueries.google.com/complete/search?client=firefox&q={searchTerms}".into(),
            ),
        }
    }

    pub fn bing() -> Self {
        SearchEngine {
            name: "Bing".into(),
            keyword: "b".into(),
            template: "https://www.bing.com/search?q={searchTerms}".into(),
            suggest_template: None,
        }
    }

    pub fn defaults() -> Vec<SearchEngine> {
        vec![Self::duckduckgo(), Self::google(), Self::bing()]
    }

    pub fn search_url(&self, terms: &str) -> Option<Url> {
        let encoded: String = url::form_urlencoded::byte_serialize(terms.as_bytes()).collect();
        Url::parse(&self.template.replace("{searchTerms}", &encoded)).ok()
    }
}

/// Interpreta a entrada da omnibox. `engines[0]` é o buscador padrão; os
/// demais podem ser escolhidos por palavra-chave (`g gatos`).
pub fn classify(input: &str, engines: &[SearchEngine]) -> Option<OmniboxInput> {
    let input = input.trim();
    if input.is_empty() {
        return None;
    }
    let default = engines.first()?;

    // "? termos" força busca.
    if let Some(rest) = input.strip_prefix('?') {
        return default.search_url(rest.trim()).map(OmniboxInput::Search);
    }

    // Palavra-chave de buscador: "g termos".
    if let Some((kw, rest)) = input.split_once(' ')
        && let Some(engine) = engines.iter().find(|e| e.keyword == kw)
        && !rest.trim().is_empty()
    {
        return engine.search_url(rest.trim()).map(OmniboxInput::Search);
    }

    if let Some(url) = as_url(input) {
        return Some(OmniboxInput::Url(url));
    }
    default.search_url(input).map(OmniboxInput::Search)
}

fn as_url(input: &str) -> Option<Url> {
    // `data:` pode ter espaços no conteúdo (`<h1 id=a class=b>`); nos
    // demais, espaço significa busca.
    let is_data = input.get(..5).is_some_and(|p| p.eq_ignore_ascii_case("data:"));
    if input.contains(char::is_whitespace) && !is_data {
        return None;
    }

    // Já tem esquema explícito.
    if let Some((scheme, _)) = input.split_once(':') {
        let scheme = scheme.to_ascii_lowercase();
        if ALLOWED_SCHEMES.contains(&scheme.as_str())
            && let Ok(url) = Url::parse(input)
        {
            // "localhost:8080" seria lido como esquema "localhost".
            return Some(url);
        }
    }

    // Caminho de arquivo absoluto.
    if input.starts_with('/') {
        return Url::from_file_path(input).ok();
    }

    let candidate = Url::parse(&format!("http://{input}")).ok()?;
    let host = candidate.host()?;
    let is_local = match &host {
        url::Host::Ipv4(_) | url::Host::Ipv6(_) => true,
        url::Host::Domain(d) => *d == "localhost" || d.ends_with(".localhost") || d.ends_with(".local"),
    };
    if is_local {
        return Some(candidate);
    }

    let url::Host::Domain(domain) = host else {
        return None;
    };
    // Exige um sufixo público conhecido (com, com.br, dev…) para não tratar
    // "arquivo.txt" ou "rust.lang" como site.
    if !domain.contains('.') || !crate::site::has_known_suffix(domain) {
        return None;
    }
    let mut url = candidate;
    // HTTPS por padrão quando o usuário não especificou esquema.
    url.set_scheme("https").ok()?;
    Some(url)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn go(input: &str) -> Option<OmniboxInput> {
        classify(input, &SearchEngine::defaults())
    }

    fn assert_url(input: &str, expected: &str) {
        match go(input) {
            Some(OmniboxInput::Url(u)) => assert_eq!(u.as_str(), expected, "{input}"),
            other => panic!("{input} → {other:?}"),
        }
    }

    fn assert_search(input: &str, host: &str) {
        match go(input) {
            Some(OmniboxInput::Search(u)) => assert_eq!(u.host_str(), Some(host), "{input}"),
            other => panic!("{input} → {other:?}"),
        }
    }

    #[test]
    fn domains_become_https_urls() {
        assert_url("exemplo.com.br", "https://exemplo.com.br/");
        assert_url("github.com/servo/servo", "https://github.com/servo/servo");
        assert_url("WWW.Exemplo.com", "https://www.exemplo.com/");
    }

    #[test]
    fn explicit_schemes_are_kept() {
        assert_url("http://exemplo.com", "http://exemplo.com/");
        assert_url("arara://history", "arara://history");
        assert_url("about:blank", "about:blank");
        match go("data:text/html,<h1 id=a class=b>oi</h1>") {
            Some(OmniboxInput::Url(u)) => assert_eq!(u.scheme(), "data"),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn local_addresses_use_http() {
        assert_url("localhost:8080/app", "http://localhost:8080/app");
        assert_url("192.168.0.1", "http://192.168.0.1/");
        assert_url("[::1]:3000", "http://[::1]:3000/");
        assert_url("impressora.local", "http://impressora.local/");
    }

    #[test]
    fn plain_text_is_search() {
        assert_search("como fazer pão", "duckduckgo.com");
        assert_search("rust.lang", "duckduckgo.com");
        assert_search("arquivo", "duckduckgo.com");
        assert_search("? exemplo.com", "duckduckgo.com");
        assert_search("javascript:alert(1)", "duckduckgo.com");
    }

    #[test]
    fn keywords_select_engine() {
        assert_search("g gatos", "www.google.com");
        assert_search("b gatos", "www.bing.com");
    }

    #[test]
    fn search_terms_are_encoded() {
        let url = SearchEngine::duckduckgo().search_url("a&b c").unwrap();
        assert_eq!(url.as_str(), "https://duckduckgo.com/?q=a%26b+c");
    }

    #[test]
    fn empty_is_none() {
        assert_eq!(go("   "), None);
    }
}

