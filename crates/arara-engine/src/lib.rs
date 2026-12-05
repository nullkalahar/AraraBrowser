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
