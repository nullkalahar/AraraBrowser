//! Envio dos relatórios de travamento, só com consentimento.
//!
//! Desligado por padrão: o usuário liga em Configurações › Privacidade. O
//! endereço vem de `ARARA_CRASH_URL` ou, num build de lançamento, de
//! `RELEASE_CRASH_URL`; sem endereço nada sai da máquina. Os relatórios já
//! são gravados sem parâmetros de URL, e os caminhos da pasta pessoal viram
//! `~` antes do envio (`arara_core::crash::upload_payload`).

use std::sync::{Arc, Mutex};
use std::time::Duration;

use arara_core::CrashStore;

/// Endereço oficial, definido no build de lançamento (`release.yml`,
/// variável `ARARA_RELEASE_CRASH_URL`).
pub const RELEASE_CRASH_URL: Option<&str> = option_env!("ARARA_RELEASE_CRASH_URL");
/// Relatórios por inicialização (evita rajadas depois de muitos travamentos).
const MAX_PER_RUN: usize = 10;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum UploadStatus {
    /// O usuário não autorizou.
    #[default]
    NoConsent,
    /// Autorizado, mas ainda não há servidor configurado.
    NoServer,
    Sending,
    Done(usize),
    Failed(String),
}

pub type SharedStatus = Arc<Mutex<UploadStatus>>;

pub fn upload_url() -> Option<String> {
    std::env::var("ARARA_CRASH_URL")
        .ok()
        .filter(|u| !u.is_empty())
        .or(RELEASE_CRASH_URL.filter(|u| !u.is_empty()).map(String::from))
}

/// Só HTTPS; HTTP apenas para um servidor local (testes).
pub(crate) fn allowed(url: &str) -> bool {
    url.starts_with("https://")
        || url.starts_with("http://127.0.0.1:")
        || url.starts_with("http://localhost:")
}

pub(crate) fn post(url: &str, body: &str) -> Result<(), String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(30)))
        .build()
        .into();
    agent
        .post(url)
        .header("Content-Type", "application/json")
        .send(body)
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// Envia os pendentes numa thread, se houver consentimento e endereço.
pub fn spawn(store: CrashStore, consent: bool, status: SharedStatus) {
    let set = move |s: UploadStatus| {
        if let Ok(mut current) = status.lock() {
            *current = s;
        }
    };
    if !consent {
        set(UploadStatus::NoConsent);
        return;
    }
    let Some(url) = upload_url().filter(|u| allowed(u)) else {
        set(UploadStatus::NoServer);
        return;
    };
    set(UploadStatus::Sending);
    let _ = std::thread::Builder::new()
        .name("crash-upload".into())
        .spawn(
            move || match store.upload_pending(MAX_PER_RUN, |body| post(&url, body)) {
                Ok(n) => {
                    if n > 0 {
                        tracing::info!("{n} relatório(s) de travamento enviado(s)");
                    }
                    set(UploadStatus::Done(n));
                },
                Err(e) => {
                    tracing::warn!("envio de relatórios de travamento: {e}");
                    set(UploadStatus::Failed(e));
                },
            },
        );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_https_or_local() {
        assert!(allowed("https://crash.arara.example/v1"));
        assert!(allowed("http://127.0.0.1:9000/x"));
        assert!(!allowed("http://crash.arara.example/v1"));
        assert!(!allowed("ftp://x"));
    }
}
