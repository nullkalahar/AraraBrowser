//! Instalação silenciosa de um pacote já verificado (`StagedUpdate`).
//!
//! O pacote é um `.tar.gz` com **uma** pasta no topo, igual à instalação:
//! - macOS: `Arara.app/Contents/MacOS/arara`
//! - Linux: `arara-<versão>-linux-<arq>/bin/arara`
//! - Windows: `arara-<versão>-windows-x64/arara.exe`
//!
//! Passos (feitos por uma cópia do executável, fora da pasta instalada, depois
//! que o navegador fechou):
//! 1. extrai numa pasta temporária ao lado da instalação (mesmo disco, para o
//!    `rename` ser atômico). Só arquivos e pastas comuns: links e caminhos que
//!    saem da pasta são recusados;
//! 2. roda o executável novo com `--version` e confere a versão;
//! 3. troca as pastas por `rename` (atual → `.old`, nova → atual). Se a
//!    segunda troca falhar, a antiga volta para o lugar;
//! 4. apaga a antiga e a temporária.
//!
//! O pacote já passou pela assinatura do manifesto e pelo SHA-256 antes de
//! chegar aqui; a verificação de `--version` só evita instalar um pacote
//! que nem abre nesta máquina.

use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

/// Caminho do executável dentro da pasta instalada, nesta plataforma.
pub fn exe_in_root() -> PathBuf {
    if cfg!(target_os = "macos") {
        PathBuf::from("Contents/MacOS/arara")
    } else if cfg!(target_os = "windows") {
        PathBuf::from("arara.exe")
    } else {
        PathBuf::from("bin/arara")
    }
}

/// Pasta instalada a partir do caminho do executável em execução, se ele
/// estiver no formato de um pacote (ex.: dentro de um `.app`). `None` para um
/// binário solto (ex.: `target/release/arara`), que não é atualizado.
pub fn install_root(exe: &Path) -> Option<PathBuf> {
    let rel = exe_in_root();
    let mut root = exe.to_path_buf();
    for _ in rel.components() {
        root = root.parent()?.to_path_buf();
    }
    if root.join(&rel) != exe {
        return None;
    }
    if cfg!(target_os = "macos") && root.extension().is_none_or(|e| e != "app") {
        return None;
    }
    if cfg!(all(unix, not(target_os = "macos"))) && exe.parent()?.file_name()? != "bin" {
        return None;
    }
    // Linux e Windows: só a instalação portátil (pacote .tar.gz/.zip) tem a
    // marca. `.deb` (em /usr), Flatpak e MSIX são atualizados pelo gerenciador
    // de pacotes do sistema e nunca por aqui.
    if !cfg!(target_os = "macos") && !root.join(PORTABLE_MARKER).is_file() {
        return None;
    }
    Some(root)
}

/// Arquivo na raiz de uma instalação portátil (Linux e Windows).
pub const PORTABLE_MARKER: &str = ".arara-portatil";

/// O pacote pode ser instalado sem o instalador do sistema?
pub fn is_installable(package: &Path) -> bool {
    package.to_str().is_some_and(|p| p.ends_with(".tar.gz"))
}

fn err(msg: impl Into<String>) -> io::Error {
    io::Error::other(msg.into())
}

/// Extrai `archive` (tar.gz) em `dest`, que precisa existir e estar vazia.
/// Devolve a única pasta do topo.
pub fn extract(archive: &Path, dest: &Path) -> io::Result<PathBuf> {
    let file = fs::File::open(archive)?;
    let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(file));
    tar.set_preserve_permissions(true);
    tar.set_overwrite(false);
    let mut top: Option<PathBuf> = None;
    for entry in tar.entries()? {
        let mut entry = entry?;
        let kind = entry.header().entry_type();
        if !(kind.is_file() || kind.is_dir()) {
            return Err(err(format!("tipo de entrada não aceito: {:?}", kind)));
        }
        let path = entry.path()?.into_owned();
        if !path
            .components()
            .all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
        {
            return Err(err(format!("caminho inválido no pacote: {}", path.display())));
        }
        let Some(first) = path.components().find(|c| matches!(c, Component::Normal(_))) else {
            continue;
        };
        let first = PathBuf::from(first.as_os_str());
        match &top {
            None => top = Some(first),
            Some(t) if *t != first => return Err(err("o pacote precisa ter uma só pasta no topo")),
            Some(_) => {},
        }
        if !entry.unpack_in(dest)? {
            return Err(err(format!("entrada fora da pasta: {}", path.display())));
        }
    }
    let top = top.ok_or_else(|| err("pacote vazio"))?;
    let root = dest.join(top);
    if !root.is_dir() {
        return Err(err("o topo do pacote não é uma pasta"));
    }
    Ok(root)
}

/// Roda `<raiz>/<exe> --version` e confere que imprime `version`.
pub fn version_check(root: &Path, version: &str) -> io::Result<()> {
    let exe = root.join(exe_in_root());
    let out = std::process::Command::new(&exe)
        .arg("--version")
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .map_err(|e| err(format!("o executável novo não abre ({}): {e}", exe.display())))?;
    let text = String::from_utf8_lossy(&out.stdout);
    if out.status.success() && text.split_whitespace().any(|w| w == version) {
        Ok(())
    } else {
        Err(err(format!(
            "o executável novo não respondeu a versão {version}: {}",
            text.trim()
        )))
    }
}

fn sibling(root: &Path, suffix: &str) -> io::Result<PathBuf> {
    let name = root
        .file_name()
        .ok_or_else(|| err("pasta de instalação sem nome"))?;
    let mut name = name.to_os_string();
    name.push(suffix);
    Ok(root.with_file_name(name))
}

/// Instala `archive` em `root` (ver o comentário do módulo). `check` recebe a
/// pasta nova antes da troca; normalmente `version_check`.
pub fn apply(archive: &Path, root: &Path, check: impl Fn(&Path) -> io::Result<()>) -> io::Result<()> {
    let staging = sibling(root, &format!(".novo-{}", std::process::id()))?;
    let backup = sibling(root, ".antigo")?;
    // Restos de uma tentativa anterior.
    for leftover in [&staging, &backup] {
        if leftover.exists() {
            fs::remove_dir_all(leftover)?;
        }
    }
    fs::create_dir(&staging)?;
    let result = (|| {
        let new_root = extract(archive, &staging)?;
        check(&new_root)?;
        fs::rename(root, &backup)?;
        if let Err(e) = fs::rename(&new_root, root) {
            // Volta a versão anterior.
            fs::rename(&backup, root)?;
            return Err(e);
        }
        Ok(())
    })();
    let _ = fs::remove_dir_all(&staging);
    if result.is_ok() {
        let _ = fs::remove_dir_all(&backup);
    }
    result
}
