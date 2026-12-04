//! Chave de site (eTLD+1), conforme a Public Suffix List.
//!
//! É a unidade de isolamento de processos (Site Isolation) e de
//! classificação "primeira parte / terceira parte" no bloqueador.

use url::Url;

/// Domínio registrável (eTLD+1): `www.bbc.co.uk` → `bbc.co.uk`.
pub fn registrable_domain(host: &str) -> Option<String> {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    let domain = psl::domain(host.as_bytes())?;
    if !domain.suffix().is_known() {
        return None;
    }
    std::str::from_utf8(domain.as_bytes()).ok().map(str::to_owned)
}

/// `true` se o domínio termina num sufixo público conhecido.
pub fn has_known_suffix(host: &str) -> bool {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    psl::suffix(host.as_bytes()).is_some_and(|s| s.is_known())
}

/// Chave de site de uma URL: `esquema://eTLD+1`. IPs e hosts sem sufixo
/// conhecido usam o host inteiro.
pub fn site_key(url: &Url) -> Option<String> {
    let host = url.host_str()?;
    let site = registrable_domain(host).unwrap_or_else(|| host.to_ascii_lowercase());
    Some(format!("{}://{}", url.scheme(), site))
}

/// Duas URLs pertencem ao mesmo site?
pub fn same_site(a: &Url, b: &Url) -> bool {
    match (site_key(a), site_key(b)) {
        (Some(x), Some(y)) => x == y,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u(s: &str) -> Url {
        Url::parse(s).unwrap()
    }

    #[test]
    fn etld_plus_one() {
        assert_eq!(registrable_domain("www.bbc.co.uk").as_deref(), Some("bbc.co.uk"));
        assert_eq!(
            registrable_domain("a.b.exemplo.com.br").as_deref(),
            Some("exemplo.com.br")
        );
        assert_eq!(
            registrable_domain("usuario.github.io").as_deref(),
            Some("usuario.github.io")
        );
        assert_eq!(registrable_domain("nao.existe"), None);
    }

    #[test]
    fn same_site_rules() {
        assert!(same_site(
            &u("https://www.exemplo.com/a"),
            &u("https://cdn.exemplo.com/b")
        ));
        assert!(!same_site(&u("https://exemplo.com"), &u("http://exemplo.com")));
        assert!(!same_site(&u("https://a.github.io"), &u("https://b.github.io")));
        assert!(same_site(&u("http://127.0.0.1:1/"), &u("http://127.0.0.1:2/")));
    }
}
