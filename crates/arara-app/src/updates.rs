//! Verificação de atualizações em segundo plano (ver `arara-update`).
//!
//! O endereço do manifesto vem de `ARARA_UPDATE_URL` ou, num build de
//! lançamento, de `RELEASE_MANIFEST_URL`. Sem endereço, o atualizador fica
//! desligado. O pacote verificado vai para `<perfil>/updates/` e a página
//! `arara://about` oferece a instalação.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use arara_update::StagedUpdate;

/// Endereço oficial do manifesto. Fica vazio até existir o servidor de lançamentos.
pub const RELEASE_MANIFEST_URL: Option<&str> = None;
pub const CHANNEL: &str = "stable";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum UpdateStatus {
    #[default]
    Disabled,
    Checking,
    UpToDate,
    Ready(StagedUpdate),
    Failed(String),
}

pub type SharedStatus = Arc<Mutex<UpdateStatus>>;

pub fn manifest_url() -> Option<String> {
    std::env::var("ARARA_UPDATE_URL")
        .ok()
        .filter(|u| !u.is_empty())
        .or(RELEASE_MANIFEST_URL.map(String::from))
}

/// Inicia a verificação numa thread. Não faz nada sem endereço configurado.
pub fn spawn_check(dir: PathBuf, status: SharedStatus) {
    let Some(url) = manifest_url() else { return };
    let set = move |s: UpdateStatus| {
        if let Ok(mut current) = status.lock() {
            *current = s;
        }
    };
    set(UpdateStatus::Checking);
    let _ = std::thread::Builder::new().name("updates".into()).spawn(move || {
        let result = arara_update::check_and_stage(&url, env!("CARGO_PKG_VERSION"), CHANNEL, &dir);
        match result {
            Ok(Some(staged)) => {
                tracing::info!(
                    "atualização {} pronta em {}",
                    staged.version,
                    staged.path.display()
                );
                set(UpdateStatus::Ready(staged));
            },
            Ok(None) => set(UpdateStatus::UpToDate),
            Err(e) => {
                tracing::warn!("atualização: {e}");
                set(UpdateStatus::Failed(e.to_string()));
            },
        }
    });
}

/// Abre o pacote verificado com o instalador do sistema.
pub fn open_installer(update: &StagedUpdate) -> std::io::Result<()> {
    let program = if cfg!(target_os = "macos") {
        "open"
    } else if cfg!(target_os = "windows") {
        "explorer"
    } else {
        "xdg-open"
    };
    std::process::Command::new(program)
        .arg(&update.path)
        .spawn()
        .map(|_| ())
}
