//! Verificação de atualizações em segundo plano (ver `arara-update`).
//!
//! O endereço do manifesto vem de `ARARA_UPDATE_URL` ou, num build de
//! lançamento, de `RELEASE_MANIFEST_URL`. Sem endereço, o atualizador fica
//! desligado. O pacote verificado vai para `<perfil>/updates/` e a página
//! `arara://about` oferece a instalação.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use arara_update::StagedUpdate;

/// Endereço oficial do manifesto, definido no build de lançamento
/// (`release.yml`, variável `ARARA_RELEASE_UPDATE_URL`). Builds locais saem
/// sem ele: o atualizador fica desligado.
pub const RELEASE_MANIFEST_URL: Option<&str> = option_env!("ARARA_RELEASE_UPDATE_URL");
/// Canal deste build (`ARARA_CHANNEL`); até a 1.0 todo lançamento é beta.
pub const CHANNEL: &str = match option_env!("ARARA_CHANNEL") {
    Some(c) => c,
    None => "beta",
};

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

/// Estado da verificação desta execução, para a instalação ao fechar.
static STATUS: OnceLock<SharedStatus> = OnceLock::new();
/// Configuração `auto_install_updates` (muda pela página de configurações).
static INSTALL_ON_EXIT: AtomicBool = AtomicBool::new(true);

pub fn set_install_on_exit(on: bool) {
    INSTALL_ON_EXIT.store(on, Ordering::Relaxed);
}

pub fn manifest_url() -> Option<String> {
    std::env::var("ARARA_UPDATE_URL")
        .ok()
        .filter(|u| !u.is_empty())
        .or(RELEASE_MANIFEST_URL.filter(|u| !u.is_empty()).map(String::from))
}

/// Inicia a verificação numa thread. Não faz nada sem endereço configurado.
pub fn spawn_check(dir: PathBuf, status: SharedStatus) {
    let _ = STATUS.set(status.clone());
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

/// Pasta instalada deste executável, se ele veio de um pacote atualizável.
pub fn current_install_root() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    arara_update::install::install_root(&exe.canonicalize().unwrap_or(exe))
}

/// Pode ser instalada sozinha ao fechar? (pacote `.tar.gz` e executável
/// dentro de uma instalação, não um binário de desenvolvimento).
pub fn installs_on_exit(update: &StagedUpdate) -> bool {
    INSTALL_ON_EXIT.load(Ordering::Relaxed)
        && arara_update::install::is_installable(&update.path)
        && current_install_root().is_some()
}

/// Chamado ao fechar o navegador: se houver atualização pronta, inicia o
/// instalador (uma cópia deste executável fora da pasta instalada), que
/// espera este processo terminar e troca a instalação.
pub fn install_on_exit() {
    let Some(status) = STATUS.get() else { return };
    let Ok(UpdateStatus::Ready(update)) = status.lock().map(|s| s.clone()) else {
        return;
    };
    if !installs_on_exit(&update) {
        return;
    }
    let (Some(root), Ok(exe)) = (current_install_root(), std::env::current_exe()) else {
        return;
    };
    let Some(dir) = update.path.parent() else { return };
    let helper = dir.join(if cfg!(windows) {
        "arara-instalador.exe"
    } else {
        "arara-instalador"
    });
    let log = dir.join("instalacao.log");
    let spawn = || -> std::io::Result<()> {
        std::fs::copy(&exe, &helper)?;
        let mut cmd = std::process::Command::new(&helper);
        cmd.arg("--apply-update")
            .arg(&update.path)
            .arg(&root)
            .arg(&update.version)
            .arg(std::process::id().to_string())
            .arg(&log)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            // Sobrevive ao fim do navegador e ao fechamento do terminal.
            cmd.process_group(0);
        }
        cmd.spawn().map(|_| ())
    };
    match spawn() {
        Ok(()) => tracing::info!("instalando a versão {} ao fechar", update.version),
        Err(e) => tracing::error!("não foi possível iniciar o instalador: {e}"),
    }
}

fn process_alive(pid: u32) -> bool {
    if cfg!(windows) {
        std::process::Command::new("tasklist")
            .args(["/FI", &format!("PID eq {pid}"), "/NH"])
            .output()
            .is_ok_and(|o| String::from_utf8_lossy(&o.stdout).contains(&pid.to_string()))
    } else {
        std::process::Command::new("/bin/kill")
            .args(["-0", &pid.to_string()])
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    }
}

/// Modo instalador: `--apply-update <pacote> <pasta> <versão> <pid> <log>`.
/// Devolve o código de saída.
pub fn run_installer(args: &[String]) -> i32 {
    let [package, root, version, pid, log] = args else {
        eprintln!("uso: --apply-update PACOTE PASTA VERSÃO PID LOG");
        return 2;
    };
    let (package, root, log) = (Path::new(package), Path::new(root), Path::new(log));
    let write_log = |msg: &str| {
        use std::io::Write;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(log) {
            let _ = writeln!(f, "{now} {msg}");
        }
    };
    // Espera o navegador (e com ele os processos de conteúdo) terminar.
    if let Ok(pid) = pid.parse::<u32>() {
        let start = std::time::Instant::now();
        while process_alive(pid) {
            if start.elapsed() > std::time::Duration::from_secs(120) {
                write_log("o navegador não fechou em 2 minutos; instalação adiada");
                return 1;
            }
            std::thread::sleep(std::time::Duration::from_millis(250));
        }
    }
    // Processos de conteúdo podem demorar um instante a mais (arquivos em uso no Windows).
    let mut last = None;
    for attempt in 0..5 {
        if attempt > 0 {
            std::thread::sleep(std::time::Duration::from_secs(2));
        }
        match arara_update::install::apply(package, root, |new| {
            arara_update::install::version_check(new, version)
        }) {
            Ok(()) => {
                write_log(&format!("versão {version} instalada em {}", root.display()));
                let _ = std::fs::remove_file(package);
                return 0;
            },
            Err(e) => last = Some(e),
        }
    }
    let e = last.map(|e| e.to_string()).unwrap_or_default();
    write_log(&format!("falha ao instalar {version}: {e}"));
    // O pacote fica: a próxima verificação o encontra de novo.
    1
}
