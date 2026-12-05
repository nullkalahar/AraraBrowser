//! Única porta de entrada para o motor Servo.
//!
//! Todo o resto do navegador fala com o motor através deste crate (o
//! `arara-app` o importa com o nome `servo`). Isso permite atualizar a versão
//! do Servo, aplicar patches ou trocar o fork mudando um único lugar.
/// Canal usado pelo servidor WebDriver para mandar comandos ao navegador.
pub use crossbeam_channel;
pub use servo::*;
/// Servidor WebDriver (protocolo W3C) do Servo.
pub use webdriver_server;

/// Origem de uma requisição e de um documento, para decidir quem pode abrir
/// páginas `arara://`.
pub mod origin {
    pub use net_traits::request::Origin as RequestOrigin;
    pub use servo_url::ImmutableOrigin;
}

/// Versão do Servo embutida.
pub const ENGINE_VERSION: &str = "0.8.0";

/// Preferências do motor que o Arara muda em relação ao padrão do Servo.
///
/// O Servo 0.8 já implementa estas APIs, mas as deixa desligadas como
/// "experimentais". A triagem do Tranco top 1.000 (docs/compat-triagem.md)
/// mostrou que a falta delas deixa páginas em branco:
/// - `IntersectionObserver`: a causa mais comum (≈25 dos 38 sites com erro de
///   JS coletado: Next.js, React, Astro; tiktok, airbnb, tumblr, intuit...);
/// - `adoptedStyleSheets`: github.com (web components do Primer);
/// - `document.fonts` (FontFace): vk.ru e quem espera fontes carregarem.
///
/// Ficam de fora, de propósito: IndexedDB (o "limpar dados do site" ainda não
/// apaga o que ele guarda — o `StorageType` do Servo 0.8 não o cobre) e Web
/// Animations (`Element.animate` sem `finished`/`getAnimations`; expor pela
/// metade faz sites que detectam a API quebrarem de outro jeito).
pub fn arara_preferences() -> Preferences {
    let mut prefs = Preferences::default();
    prefs.dom_intersection_observer_enabled = true;
    prefs.dom_adoptedstylesheet_enabled = true;
    prefs.dom_fontface_enabled = true;
    prefs
}

#[cfg(test)]
mod tests {
    #[test]
    fn web_platform_features_on() {
        let p = super::arara_preferences();
        assert!(p.dom_intersection_observer_enabled);
        assert!(p.dom_adoptedstylesheet_enabled);
        assert!(p.dom_fontface_enabled);
        // Fora até cobrir a limpeza de dados do site.
        assert!(!p.dom_indexeddb_enabled);
        assert!(!p.dom_web_animations_enabled);
    }
}
