//! "Site não funciona" (menu › `arara://report`).
//!
//! O navegador guarda aqui o rascunho (endereço e erros do console da aba)
//! ao abrir a página; a página mostra tudo e só envia quando o usuário
//! clica. O endereço vem de `ARARA_COMPAT_URL` ou, num build de lançamento,
//! de [`RELEASE_COMPAT_URL`]; sem endereço nada sai da máquina.

use std::sync::{Arc, Mutex};

use arara_core::CompatReport;
use url::Url;

/// Endereço oficial (`…/v1/compat`). Fica vazio até existir o servidor.
pub const RELEASE_COMPAT_URL: Option<&str> = None;

#[derive(Clone, Debug, PartialEq)]
pub struct Draft {
    pub url: Url,
    pub console_errors: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum Status {
    #[default]
    Idle,
    Sending,
    Sent,
    NoServer,
    Failed(String),
}

#[derive(Debug, Default)]
pub struct State {
    pub draft: Option<Draft>,
    pub status: Status,
}

pub type Shared = Arc<Mutex<State>>;

pub fn upload_url() -> Option<String> {
    std::env::var("ARARA_COMPAT_URL")
        .ok()
        .filter(|u| !u.is_empty())
        .or(RELEASE_COMPAT_URL.map(String::from))
        .filter(|u| crate::crash_upload::allowed(u))
}

/// Envia numa thread; o estado fica em `shared.status`.
pub fn send(shared: Shared, report: CompatReport) {
    let set = {
        let shared = shared.clone();
        move |s: Status| {
            if let Ok(mut state) = shared.lock() {
                state.status = s;
            }
        }
    };
    let Some(url) = upload_url() else {
        set(Status::NoServer);
        return;
    };
    let Ok(body) = serde_json::to_string(&report) else {
        set(Status::Failed("serialização".into()));
        return;
    };
    set(Status::Sending);
    let spawned = std::thread::Builder::new().name("compat-report".into()).spawn({
        let set = set.clone();
        move || match crate::crash_upload::post(&url, &body) {
            Ok(()) => set(Status::Sent),
            Err(e) => {
                tracing::warn!("relatório de compatibilidade: {e}");
                set(Status::Failed(e));
            },
        }
    });
    if let Err(e) = spawned {
        set(Status::Failed(e.to_string()));
    }
}
