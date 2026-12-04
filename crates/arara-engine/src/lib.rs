//! Única porta de entrada para o motor Servo.
//!
//! Todo o resto do navegador fala com o motor através deste crate. Isso
//! permite atualizar ou trocar a versão do Servo mudando um único lugar.
pub use servo;
