//! HTTPS-First: navegações de topo em `http://` são promovidas para
//! `https://`. Se o site não suportar HTTPS, o navegador mostra um aviso e o
//! usuário pode abrir a versão insegura, que fica lembrada como exceção.

use std::collections::HashSet;

use url::Url;

#[derive(Debug, Default)]
pub struct HttpsFirst {
    enabled: bool,
    /// Hosts para os quais o usuário aceitou HTTP.
    exceptions: HashSet<String>,
}

impl HttpsFirst {
    pub fn new(enabled: bool) -> Self {
        HttpsFirst {
            enabled,
            exceptions: HashSet::new(),
        }
    }

    pub fn enabled(&self) -> bool {
        self.enabled
    }

    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
    }

    /// Devolve a URL promovida para HTTPS, se ela deve ser promovida.
    pub fn upgrade(&self, url: &Url) -> Option<Url> {
        if !self.enabled || url.scheme() != "http" {
            return None;
        }
        let host = url.host_str()?;
        if is_local(url) || self.exceptions.contains(host) {
            return None;
        }
        let mut upgraded = url.clone();
        upgraded.set_scheme("https").ok()?;
        // Porta 80 explícita vira a padrão do HTTPS.
        if url.port() == Some(80) {
            upgraded.set_port(None).ok()?;
        }
        Some(upgraded)
    }

    pub fn allow_http(&mut self, host: &str) {
        self.exceptions.insert(host.to_ascii_lowercase());
    }
}

fn is_local(url: &Url) -> bool {
    match url.host() {
        Some(url::Host::Ipv4(ip)) => ip.is_loopback() || ip.is_private() || ip.is_link_local(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        Some(url::Host::Domain(d)) => {
            d == "localhost" || d.ends_with(".localhost") || d.ends_with(".local") || d.ends_with(".test")
        },
        None => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn up(policy: &HttpsFirst, s: &str) -> Option<String> {
        policy.upgrade(&Url::parse(s).unwrap()).map(|u| u.to_string())
    }

    #[test]
    fn upgrades_public_http() {
        let p = HttpsFirst::new(true);
        assert_eq!(
            up(&p, "http://exemplo.com/a?b").as_deref(),
            Some("https://exemplo.com/a?b")
        );
        assert_eq!(
            up(&p, "http://exemplo.com:80/").as_deref(),
            Some("https://exemplo.com/")
        );
        assert_eq!(up(&p, "https://exemplo.com/"), None);
    }

    #[test]
    fn leaves_local_and_exceptions() {
        let mut p = HttpsFirst::new(true);
        assert_eq!(up(&p, "http://localhost:3000/"), None);
        assert_eq!(up(&p, "http://192.168.1.10/"), None);
        p.allow_http("antigo.com");
        assert_eq!(up(&p, "http://antigo.com/"), None);
    }

    #[test]
    fn disabled_does_nothing() {
        assert_eq!(up(&HttpsFirst::new(false), "http://exemplo.com/"), None);
    }
}
