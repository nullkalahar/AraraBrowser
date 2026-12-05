//! Relatórios "Site não funciona" (`arara://report` → `POST /v1/compat`).
//!
//! O usuário vê exatamente este conteúdo antes de enviar. Da página vai só a
//! origem e o caminho (sem consulta, fragmento nem credenciais); do console,
//! no máximo [`MAX_CONSOLE`] mensagens de erro curtas. O coletor chama
//! [`CompatReport::sanitize`] de novo, então um cliente modificado não
//! consegue gravar mais do que isso.

use serde::{Deserialize, Serialize};
use url::Url;

/// Mensagens de erro do console enviadas no máximo.
pub const MAX_CONSOLE: usize = 10;
/// Tamanho máximo de cada mensagem do console.
pub const MAX_CONSOLE_CHARS: usize = 300;
/// Tamanho máximo da descrição escrita pelo usuário.
pub const MAX_DESCRIPTION_CHARS: usize = 1000;

/// O que não funciona, escolhido pelo usuário.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CompatProblem {
    /// A página não carrega ou fica em branco.
    NoLoad,
    /// Layout quebrado ou texto ilegível.
    Layout,
    /// Vídeo ou áudio não toca.
    Media,
    /// Login, formulário ou pagamento não funciona.
    Login,
    /// Lento ou travando.
    Slow,
    Other,
}

impl CompatProblem {
    pub const ALL: [CompatProblem; 6] = [
        CompatProblem::NoLoad,
        CompatProblem::Layout,
        CompatProblem::Media,
        CompatProblem::Login,
        CompatProblem::Slow,
        CompatProblem::Other,
    ];

    pub fn id(self) -> &'static str {
        match self {
            CompatProblem::NoLoad => "no-load",
            CompatProblem::Layout => "layout",
            CompatProblem::Media => "media",
            CompatProblem::Login => "login",
            CompatProblem::Slow => "slow",
            CompatProblem::Other => "other",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.id() == id)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompatReport {
    /// Segundos desde a época Unix.
    pub time: i64,
    /// Origem e caminho da página, sem consulta nem fragmento.
    pub url: String,
    pub problem: CompatProblem,
    #[serde(default)]
    pub description: String,
    /// Últimas mensagens de erro do console da página.
    #[serde(default)]
    pub console_errors: Vec<String>,
    pub version: String,
    pub os: String,
    pub arch: String,
}

impl CompatReport {
    /// Monta o relatório já limpo. `None` se a página não for http(s).
    pub fn new(
        page: &Url,
        problem: CompatProblem,
        description: &str,
        console_errors: &[String],
    ) -> Option<Self> {
        let mut r = CompatReport {
            time: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_secs() as i64),
            url: page.to_string(),
            problem,
            description: description.to_owned(),
            console_errors: console_errors.to_vec(),
            version: env!("CARGO_PKG_VERSION").into(),
            os: std::env::consts::OS.into(),
            arch: std::env::consts::ARCH.into(),
        };
        r.sanitize().then_some(r)
    }

    /// Aplica os limites de privacidade e tamanho. `false` se o relatório
    /// não deve ser aceito (página que não é http(s)).
    pub fn sanitize(&mut self) -> bool {
        let Some(url) = Url::parse(&self.url)
            .ok()
            .filter(|u| matches!(u.scheme(), "http" | "https") && u.host_str().is_some())
        else {
            return false;
        };
        self.url = crate::crash::redact_url(&url).chars().take(500).collect();
        self.description = self
            .description
            .trim()
            .chars()
            .take(MAX_DESCRIPTION_CHARS)
            .collect();
        let n = self.console_errors.len();
        self.console_errors = self
            .console_errors
            .drain(n.saturating_sub(MAX_CONSOLE)..)
            .map(|m| m.chars().take(MAX_CONSOLE_CHARS).collect())
            .collect();
        let short = |s: &mut String| *s = s.chars().take(40).collect();
        short(&mut self.version);
        short(&mut self.os);
        short(&mut self.arch);
        true
    }

    /// Host da página (para agrupar no painel de compatibilidade).
    pub fn host(&self) -> Option<String> {
        Url::parse(&self.url).ok()?.host_str().map(str::to_owned)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_query_and_limits_sizes() {
        let url = Url::parse("https://user:senha@loja.com.br/carrinho?token=abc#x").unwrap();
        let errors: Vec<String> = (0..25).map(|i| format!("erro {i} {}", "x".repeat(500))).collect();
        let r = CompatReport::new(&url, CompatProblem::Login, &"y".repeat(5000), &errors).unwrap();
        assert_eq!(r.url, "https://loja.com.br/carrinho");
        assert_eq!(r.description.chars().count(), MAX_DESCRIPTION_CHARS);
        assert_eq!(r.console_errors.len(), MAX_CONSOLE);
        assert!(r.console_errors[0].starts_with("erro 15 "));
        assert!(
            r.console_errors
                .iter()
                .all(|e| e.chars().count() <= MAX_CONSOLE_CHARS)
        );
        assert_eq!(r.host().as_deref(), Some("loja.com.br"));
    }

    #[test]
    fn rejects_internal_pages() {
        let url = Url::parse("arara://settings/").unwrap();
        assert!(CompatReport::new(&url, CompatProblem::Other, "", &[]).is_none());
        let url = Url::parse("file:///Users/eu/x.html").unwrap();
        assert!(CompatReport::new(&url, CompatProblem::Other, "", &[]).is_none());
    }

    #[test]
    fn problem_ids_roundtrip() {
        for p in CompatProblem::ALL {
            assert_eq!(CompatProblem::from_id(p.id()), Some(p));
            let json = serde_json::to_string(&p).unwrap();
            assert_eq!(json, format!("\"{}\"", p.id()));
        }
        assert_eq!(CompatProblem::from_id("rm"), None);
    }
}
