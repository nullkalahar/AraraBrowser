//! Comandos do navegador e atalhos de teclado (iguais aos do Chrome, para
//! que o usuário não precise reaprender nada).

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "kebab-case")]
pub enum Command {
    NewTab,
    NewWindow,
    NewPrivateWindow,
    CloseTab,
    ReopenClosedTab,
    NextTab,
    PreviousTab,
    /// Cmd+1..8 → índice 0..7.
    SelectTab {
        index: usize,
    },
    SelectLastTab,
    FocusLocation,
    Back,
    Forward,
    Reload,
    HardReload,
    Stop,
    ZoomIn,
    ZoomOut,
    ZoomReset,
    Find,
    Bookmark,
    ShowHistory,
    ShowBookmarks,
    ShowDownloads,
    ShowSettings,
    ShowAbout,
    /// "Site não funciona": abre `arara://report` com o endereço e os erros
    /// do console da aba atual.
    ReportSite,
    ToggleDevTools,
    /// Relê a árvore do DOM da aba inspecionada (`arara://inspect`).
    InspectRefresh,
    /// Seleciona o elemento `node` no inspetor e lê o estilo computado dele.
    InspectStyle {
        node: u32,
    },
    Print,
    Quit,
}

/// Um atalho já normalizado: `primary` é Cmd no macOS e Ctrl nos demais.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Shortcut<'a> {
    pub primary: bool,
    pub shift: bool,
    pub alt: bool,
    /// Tecla lógica em minúsculas (`"t"`, `"1"`, `"tab"`, `"f5"`, `"arrowleft"`…).
    pub key: &'a str,
}

impl Shortcut<'_> {
    /// Converte uma combinação de teclas em comando, se houver.
    pub fn command(&self) -> Option<Command> {
        use Command::*;
        let Shortcut {
            primary,
            shift,
            alt,
            key,
        } = *self;
        let cmd = match (primary, shift, alt, key) {
            (true, false, false, "t") => NewTab,
            (true, false, false, "n") => NewWindow,
            (true, true, false, "n") => NewPrivateWindow,
            (true, false, false, "w") => CloseTab,
            (true, true, false, "t") => ReopenClosedTab,
            (true, false, false, "tab") | (true, true, false, "]") => NextTab,
            (true, true, false, "tab") | (true, true, false, "[") => PreviousTab,
            (true, false, false, "9") => SelectLastTab,
            (true, false, false, d) if d.len() == 1 && ("1"..="8").contains(&d) => SelectTab {
                index: d.parse::<usize>().ok()? - 1,
            },
            (true, false, false, "l") | (false, false, false, "f6") => FocusLocation,
            (true, false, false, "[") | (false, false, true, "arrowleft") => Back,
            (true, false, false, "]") | (false, false, true, "arrowright") => Forward,
            (true, false, false, "r") | (false, false, false, "f5") => Reload,
            (true, true, false, "r") | (true, false, false, "f5") => HardReload,
            (false, false, false, "escape") => Stop,
            (true, _, false, "=") | (true, _, false, "+") => ZoomIn,
            (true, false, false, "-") => ZoomOut,
            (true, false, false, "0") => ZoomReset,
            (true, false, false, "f") => Find,
            (true, false, false, "d") => Bookmark,
            (true, false, false, "y") | (true, false, false, "h") => ShowHistory,
            (true, true, false, "b") => ShowBookmarks,
            (true, true, false, "j") => ShowDownloads,
            (true, false, false, ",") => ShowSettings,
            (true, false, true, "i") | (false, false, false, "f12") => ToggleDevTools,
            (true, false, false, "p") => Print,
            (true, false, false, "q") => Quit,
            _ => return None,
        };
        Some(cmd)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sc(primary: bool, shift: bool, key: &str) -> Option<Command> {
        Shortcut {
            primary,
            shift,
            alt: false,
            key,
        }
        .command()
    }

    #[test]
    fn chrome_compatible_shortcuts() {
        assert_eq!(sc(true, false, "t"), Some(Command::NewTab));
        assert_eq!(sc(true, true, "t"), Some(Command::ReopenClosedTab));
        assert_eq!(sc(true, false, "1"), Some(Command::SelectTab { index: 0 }));
        assert_eq!(sc(true, false, "8"), Some(Command::SelectTab { index: 7 }));
        assert_eq!(sc(true, false, "9"), Some(Command::SelectLastTab));
        assert_eq!(sc(true, true, "r"), Some(Command::HardReload));
        assert_eq!(sc(false, false, "t"), None);
    }

    #[test]
    fn commands_serialize_for_the_ui_bridge() {
        let json = serde_json::to_string(&Command::SelectTab { index: 2 }).unwrap();
        assert_eq!(json, r#"{"cmd":"select-tab","index":2}"#);
        let back: Command = serde_json::from_str(r#"{"cmd":"new-tab"}"#).unwrap();
        assert_eq!(back, Command::NewTab);
    }
}
