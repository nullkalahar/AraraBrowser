//! Ferramentas de desenvolvedor (servidor remoto do Servo).
//!
//! O Servo traz um servidor compatível com o protocolo do Firefox DevTools:
//! o desenvolvedor conecta pelo `about:debugging` do Firefox. Ele só liga
//! quando o usuário ativa a opção (configurações ou `--devtools`), escuta
//! apenas em 127.0.0.1 e só aceita conexão nos minutos seguintes a um pedido
//! explícito (Cmd/Ctrl+Alt+I ou F12), para que outro programa local não se
//! conecte sem o usuário saber.

use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use servo::{AllowOrDenyRequest, ServoDelegate, ServoError};

/// Endereço do servidor (porta padrão do `about:debugging` do Firefox).
pub const LISTEN_ADDRESS: &str = "127.0.0.1:6080";
/// Janela para conectar após o pedido do usuário.
pub const CONNECT_WINDOW: Duration = Duration::from_secs(120);

#[derive(Default)]
pub struct DevtoolsState {
    pub enabled: bool,
    /// Porta em que o servidor subiu (0 = ainda não subiu).
    port: AtomicU16,
    armed_until: Mutex<Option<Instant>>,
}

impl DevtoolsState {
    pub fn new(enabled: bool) -> Arc<Self> {
        Arc::new(DevtoolsState {
            enabled,
            ..Default::default()
        })
    }

    pub fn port(&self) -> Option<u16> {
        match self.port.load(Ordering::Relaxed) {
            0 => None,
            p => Some(p),
        }
    }

    /// O usuário pediu as ferramentas: aceita conexões por `CONNECT_WINDOW`.
    pub fn arm(&self) {
        if let Ok(mut until) = self.armed_until.lock() {
            *until = Some(Instant::now() + CONNECT_WINDOW);
        }
    }

    pub fn armed(&self) -> bool {
        self.armed_until
            .lock()
            .ok()
            .and_then(|u| *u)
            .is_some_and(|u| Instant::now() < u)
    }
}

/// Delegate global do Servo (eventos que não pertencem a uma webview).
pub struct AraraServoDelegate {
    pub devtools: Arc<DevtoolsState>,
}

impl ServoDelegate for AraraServoDelegate {
    fn notify_error(&self, error: ServoError) {
        tracing::warn!("erro do motor: {error:?}");
    }

    fn notify_devtools_server_started(&self, port: u16, _token: String) {
        tracing::info!("ferramentas de desenvolvedor em 127.0.0.1:{port}");
        self.devtools.port.store(port, Ordering::Relaxed);
    }

    fn request_devtools_connection(&self, request: AllowOrDenyRequest) {
        if self.devtools.armed() {
            tracing::info!("conexão das ferramentas de desenvolvedor aceita");
            request.allow();
        } else {
            tracing::warn!("conexão das ferramentas de desenvolvedor recusada: abra-as antes (F12)");
            request.deny();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arming_window() {
        let s = DevtoolsState::new(true);
        assert!(!s.armed());
        s.arm();
        assert!(s.armed());
        *s.armed_until.lock().unwrap() = Some(Instant::now() - Duration::from_secs(1));
        assert!(!s.armed());
    }
}
