//! Integração do Arara com o sistema operacional.
//!
//! - [`default_browser`]: virar o navegador padrão (macOS, Windows, Linux).
//! - [`instance`]: uma instância por perfil recebe as URLs abertas depois
//!   (`arara https://…` vindo do sistema) em vez de abrir outra janela.
//! - [`on_open_url`]: no macOS, links abertos pelo sistema chegam por evento
//!   Apple (`GURL`), não pelo argv.

pub mod default_browser;
pub mod instance;
#[cfg(target_os = "macos")]
mod macos;

/// Registra quem recebe as URLs que o sistema manda abrir (macOS). Chame na
/// thread principal, antes de rodar o loop de eventos, e de novo depois que o
/// aplicativo terminar de abrir (o AppKit pode trocar o tratador). Nos
/// outros sistemas as URLs chegam pelo argv e esta função não faz nada.
pub fn on_open_url(callback: impl Fn(String) + Send + Sync + 'static) {
    #[cfg(target_os = "macos")]
    macos::register(Box::new(callback));
    #[cfg(not(target_os = "macos"))]
    drop(callback);
}
