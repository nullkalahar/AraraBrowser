//! Única porta de entrada para o motor Servo.
//!
//! Todo o resto do navegador fala com o motor através deste crate (o
//! `arara-app` o importa com o nome `servo`). Isso permite atualizar a versão
//! do Servo, aplicar patches ou trocar o fork mudando um único lugar.
pub use servo::*;

/// Versão do Servo embutida.
pub const ENGINE_VERSION: &str = "0.8.0";
