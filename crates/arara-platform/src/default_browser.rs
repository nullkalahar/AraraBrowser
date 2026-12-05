//! Virar o navegador padrão do sistema.
//!
//! | SO      | Como                                                                 |
//! |---------|----------------------------------------------------------------------|
//! | macOS   | `LSSetDefaultHandlerForURLScheme` (http, https) e `public.html`, via `osascript`; o sistema pede confirmação |
//! | Windows | registra `Capabilities`/`URLAssociations` em HKCU e abre Configurações › Apps padrão (o Windows 10+ não deixa programas trocarem o padrão sozinhos) |
//! | Linux   | `xdg-settings set default-web-browser`, criando o `.desktop` do usuário se o pacote portátil não instalou um |
//!
//! Nada aqui roda sozinho: só quando o usuário pede (`arara://welcome`,
//! Configurações).

use std::path::{Path, PathBuf};
use std::process::Command;

/// Identificador do pacote no macOS (o mesmo do `Info.plist`).
pub const MACOS_BUNDLE_ID: &str = "br.arara.browser";
/// ProgIds registrados no Windows.
pub const WINDOWS_URL_PROGID: &str = "AraraURL";
pub const WINDOWS_HTML_PROGID: &str = "AraraHTML";
const WINDOWS_CLIENT_KEY: &str = r"Software\Clients\StartMenuInternet\Arara";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Default,
    NotDefault,
    /// Não deu para saber (sem `xdg-settings`, pacote MSIX…).
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Pronto (no macOS, depois que o usuário confirmar no aviso do sistema).
    Done,
    /// Abrimos a tela do sistema onde o usuário escolhe o navegador.
    SettingsOpened,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    /// Rodando fora de uma instalação (ex.: `cargo run` no macOS, sem o `.app`).
    NotInstalled,
    /// Dentro do Flatpak a escolha é feita nas configurações do sistema.
    Sandboxed,
    Failed(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::NotInstalled => f.write_str("o Arara não está instalado como aplicativo"),
            Error::Sandboxed => f.write_str("escolha o navegador padrão nas configurações do sistema"),
            Error::Failed(e) => f.write_str(e),
        }
    }
}

fn run(program: &str, args: &[&str]) -> Result<String, Error> {
    let out = Command::new(program)
        .args(args)
        .output()
        .map_err(|e| Error::Failed(format!("{program}: {e}")))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
    } else {
        Err(Error::Failed(format!(
            "{program}: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        )))
    }
}

fn current_exe() -> Result<PathBuf, Error> {
    std::env::current_exe().map_err(|e| Error::Failed(e.to_string()))
}

pub fn status() -> Status {
    if cfg!(target_os = "macos") {
        macos_status()
    } else if cfg!(windows) {
        windows_status()
    } else {
        linux_status()
    }
}

pub fn make_default() -> Result<Outcome, Error> {
    if cfg!(target_os = "macos") {
        macos_make_default()
    } else if cfg!(windows) {
        windows_make_default()
    } else {
        linux_make_default()
    }
}

// ---------------------------------------------------------------- macOS

/// O `.app` que contém o executável (`…/Arara.app/Contents/MacOS/arara`).
pub fn macos_bundle_of(exe: &Path) -> Option<PathBuf> {
    exe.ancestors()
        .find(|p| p.extension().is_some_and(|e| e == "app"))
        .map(Path::to_path_buf)
}

fn jxa(script: &str) -> Result<String, Error> {
    run("/usr/bin/osascript", &["-l", "JavaScript", "-e", script])
}

fn macos_status() -> Status {
    let Some(bundle) = current_exe().ok().as_deref().and_then(macos_bundle_of) else {
        return Status::NotDefault;
    };
    let script = "ObjC.import('AppKit');\
        var u = $.NSWorkspace.sharedWorkspace.URLForApplicationToOpenURL($.NSURL.URLWithString('https://example.com/'));\
        u.isNil() ? '' : ObjC.unwrap(u.path)";
    match jxa(script) {
        Ok(path) if Path::new(&path) == bundle => Status::Default,
        Ok(_) => Status::NotDefault,
        Err(_) => Status::Unknown,
    }
}

fn macos_make_default() -> Result<Outcome, Error> {
    if current_exe().ok().as_deref().and_then(macos_bundle_of).is_none() {
        return Err(Error::NotInstalled);
    }
    // O macOS mostra o aviso "Usar o Arara como navegador padrão?".
    let script = format!(
        "ObjC.import('CoreServices');\
         var id = $('{MACOS_BUNDLE_ID}');\
         var a = $.LSSetDefaultHandlerForURLScheme($('http'), id);\
         var b = $.LSSetDefaultHandlerForURLScheme($('https'), id);\
         $.LSSetDefaultRoleHandlerForContentType($('public.html'), $.kLSRolesViewer, id);\
         a + ',' + b"
    );
    let codes = jxa(&script)?;
    if codes.split(',').all(|c| c.trim() == "0") {
        Ok(Outcome::Done)
    } else {
        Err(Error::Failed(format!("LaunchServices: {codes}")))
    }
}

// ---------------------------------------------------------------- Windows

/// Chamadas a `reg add` que registram o Arara como navegador do usuário.
pub fn windows_registry_commands(exe: &str) -> Vec<Vec<String>> {
    let open = format!("\"{exe}\" \"%1\"");
    let icon = format!("\"{exe}\",0");
    let caps = format!(r"HKCU\{WINDOWS_CLIENT_KEY}\Capabilities");
    let value = |key: &str, name: Option<&str>, data: &str| {
        let mut args = vec!["add".to_owned(), key.to_owned()];
        match name {
            Some(n) => args.extend(["/v".into(), n.to_owned()]),
            None => args.push("/ve".into()),
        }
        args.extend(["/d".into(), data.to_owned(), "/f".into()]);
        args
    };
    let mut cmds = Vec::new();
    for (progid, label) in [
        (WINDOWS_URL_PROGID, "Arara URL"),
        (WINDOWS_HTML_PROGID, "Arara HTML"),
    ] {
        let base = format!(r"HKCU\Software\Classes\{progid}");
        cmds.push(value(&base, None, label));
        if progid == WINDOWS_URL_PROGID {
            cmds.push(value(&base, Some("URL Protocol"), ""));
        }
        cmds.push(value(&format!(r"{base}\DefaultIcon"), None, &icon));
        cmds.push(value(&format!(r"{base}\shell\open\command"), None, &open));
    }
    cmds.push(value(&format!(r"HKCU\{WINDOWS_CLIENT_KEY}"), None, "Arara"));
    cmds.push(value(
        &format!(r"HKCU\{WINDOWS_CLIENT_KEY}\shell\open\command"),
        None,
        &format!("\"{exe}\""),
    ));
    cmds.push(value(&caps, Some("ApplicationName"), "Arara"));
    cmds.push(value(&caps, Some("ApplicationIcon"), &icon));
    cmds.push(value(
        &caps,
        Some("ApplicationDescription"),
        "Navegador rápido, seguro e privado",
    ));
    for scheme in ["http", "https"] {
        cmds.push(value(
            &format!(r"{caps}\URLAssociations"),
            Some(scheme),
            WINDOWS_URL_PROGID,
        ));
    }
    for ext in [".html", ".htm"] {
        cmds.push(value(
            &format!(r"{caps}\FileAssociations"),
            Some(ext),
            WINDOWS_HTML_PROGID,
        ));
    }
    cmds.push(value(
        r"HKCU\Software\RegisteredApplications",
        Some("Arara"),
        &format!(r"{WINDOWS_CLIENT_KEY}\Capabilities"),
    ));
    cmds
}

fn windows_status() -> Status {
    let key = r"HKCU\Software\Microsoft\Windows\Shell\Associations\UrlAssociations\https\UserChoice";
    match run("reg", &["query", key, "/v", "ProgId"]) {
        Ok(out) if out.contains(WINDOWS_URL_PROGID) => Status::Default,
        Ok(_) => Status::NotDefault,
        Err(_) => Status::Unknown,
    }
}

fn windows_make_default() -> Result<Outcome, Error> {
    let exe = current_exe()?.to_string_lossy().into_owned();
    for args in windows_registry_commands(&exe) {
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        run("reg", &args)?;
    }
    // Desde o Windows 10, só o usuário troca o padrão, na tela de Apps padrão.
    Command::new("explorer.exe")
        .arg("ms-settings:defaultapps?registeredAppUser=Arara")
        .spawn()
        .map_err(|e| Error::Failed(e.to_string()))?;
    Ok(Outcome::SettingsOpened)
}

// ---------------------------------------------------------------- Linux

/// Nome do `.desktop` desta instalação.
pub fn linux_desktop_id() -> &'static str {
    if std::env::var_os("FLATPAK_ID").is_some() {
        "br.arara.Browser.desktop"
    } else {
        "arara.desktop"
    }
}

/// `.desktop` do usuário para o pacote portátil (o `.deb` instala o seu).
pub fn linux_desktop_entry(exe: &str) -> String {
    let exec = exe.replace('\\', "\\\\").replace('"', "\\\"");
    format!(
        "[Desktop Entry]\nType=Application\nName=Arara\nGenericName=Navegador\n\
         Comment=Navegador rápido, seguro e privado\nExec=\"{exec}\" %U\nIcon=arara\nTerminal=false\n\
         Categories=Network;WebBrowser;\nMimeType=text/html;x-scheme-handler/http;x-scheme-handler/https;\n\
         StartupWMClass=arara\n"
    )
}

fn xdg_data_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    match std::env::var_os("XDG_DATA_HOME") {
        Some(d) => dirs.push(PathBuf::from(d)),
        None => {
            if let Some(home) = std::env::var_os("HOME") {
                dirs.push(PathBuf::from(home).join(".local/share"));
            }
        },
    }
    let system = std::env::var("XDG_DATA_DIRS").unwrap_or_else(|_| "/usr/local/share:/usr/share".into());
    dirs.extend(system.split(':').filter(|d| !d.is_empty()).map(PathBuf::from));
    dirs
}

fn linux_status() -> Status {
    match run("xdg-settings", &["get", "default-web-browser"]) {
        Ok(id) if id == linux_desktop_id() => Status::Default,
        Ok(_) => Status::NotDefault,
        Err(_) => Status::Unknown,
    }
}

fn linux_make_default() -> Result<Outcome, Error> {
    if std::env::var_os("FLATPAK_ID").is_some() {
        return Err(Error::Sandboxed);
    }
    let id = linux_desktop_id();
    let installed = xdg_data_dirs()
        .iter()
        .any(|d| d.join("applications").join(id).is_file());
    if !installed {
        let dir = xdg_data_dirs()
            .into_iter()
            .next()
            .ok_or_else(|| Error::Failed("sem pasta pessoal".into()))?
            .join("applications");
        std::fs::create_dir_all(&dir).map_err(|e| Error::Failed(e.to_string()))?;
        let exe = current_exe()?.to_string_lossy().into_owned();
        std::fs::write(dir.join(id), linux_desktop_entry(&exe)).map_err(|e| Error::Failed(e.to_string()))?;
        let _ = run("update-desktop-database", &[&dir.to_string_lossy()]);
    }
    run("xdg-settings", &["set", "default-web-browser", id])?;
    Ok(Outcome::Done)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_app_bundle() {
        assert_eq!(
            macos_bundle_of(Path::new("/Applications/Arara.app/Contents/MacOS/arara")),
            Some(PathBuf::from("/Applications/Arara.app"))
        );
        assert_eq!(macos_bundle_of(Path::new("/x/target/release/arara")), None);
    }

    #[test]
    fn registers_http_and_https_with_the_progid() {
        let cmds = windows_registry_commands(r"C:\Arara\arara.exe");
        let joined: Vec<String> = cmds.iter().map(|c| c.join(" ")).collect();
        assert!(
            joined
                .iter()
                .all(|c| c.starts_with("add HKCU\\") && c.ends_with(" /f"))
        );
        assert!(joined.contains(
            &r#"add HKCU\Software\Classes\AraraURL\shell\open\command /ve /d "C:\Arara\arara.exe" "%1" /f"#.to_owned()
        ));
        for scheme in ["http", "https"] {
            assert!(joined.contains(&format!(
                r"add HKCU\Software\Clients\StartMenuInternet\Arara\Capabilities\URLAssociations /v {scheme} /d AraraURL /f"
            )));
        }
        assert!(
            joined
                .iter()
                .any(|c| c.contains("RegisteredApplications /v Arara"))
        );
    }

    #[test]
    fn desktop_entry_quotes_the_path() {
        let entry = linux_desktop_entry("/home/eu/Meus Apps/arara/bin/arara");
        assert!(entry.contains("Exec=\"/home/eu/Meus Apps/arara/bin/arara\" %U\n"));
        assert!(entry.contains("x-scheme-handler/https"));
    }
}
