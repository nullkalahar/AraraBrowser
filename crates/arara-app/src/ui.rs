//! Mensagens trocadas entre a interface (HTML) e o núcleo do navegador.

use arara_core::Command;
use serde::{Deserialize, Serialize};

/// Mensagem da UI para o núcleo. Ou um comando de navegador comum (o mesmo
/// disparado por atalhos), ou uma ação específica da interface.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(untagged)]
pub enum UiMessage {
    Ui(UiAction),
    Command(Command),
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(tag = "cmd", rename_all = "kebab-case")]
pub enum UiAction {
    /// A UI terminou de carregar e pode receber estado.
    UiReady,
    /// Texto digitado na omnibox.
    Navigate {
        input: String,
    },
    Activate {
        id: u64,
    },
    Close {
        id: u64,
    },
    Pin {
        id: u64,
        pinned: bool,
    },
    /// A UI precisa de mais (ou menos) altura, ex.: lista de sugestões aberta.
    UiHeight {
        px: f32,
    },
    UiFocus,
    FocusContent,
    ShieldToggle,
    /// As configurações mudaram (enviado pela página `arara://settings`).
    SettingsChanged,
    /// Limpar dados de navegação desde `since` (segundos Unix; 0 = tudo).
    ClearBrowsingData {
        since: i64,
    },
    /// Abrir o menu principal; `right` é a borda direita do botão (px CSS).
    ShowMenu {
        right: f32,
    },
    /// A webview de pop-ups terminou de carregar.
    PopupReady,
    /// Localizar na página: `dir` 1 avança, -1 volta (mesma consulta) ou recomeça (consulta nova).
    FindQuery {
        query: String,
        #[serde(default = "one")]
        dir: i32,
    },
    /// Fechar a barra de localizar e limpar os destaques.
    FindClose,
    /// Resposta a um pop-up (`<select>`, menu de contexto ou diálogo).
    ControlResponse {
        ok: bool,
        #[serde(default)]
        choice: Option<usize>,
        #[serde(default)]
        value: Option<String>,
    },
}

/// Estado enviado do núcleo para a UI a cada mudança.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UiState {
    pub tabs: Vec<UiTab>,
    pub display_url: String,
    pub secure: bool,
    pub loading: bool,
    pub can_back: bool,
    pub can_forward: bool,
    pub bookmarked: bool,
    pub shield_on: bool,
    pub blocked: u32,
    pub private: bool,
    /// Downloads na lista (0 esconde o botão), em andamento e progresso
    /// conjunto (0–1; negativo = tamanho desconhecido).
    pub downloads: usize,
    pub downloads_active: usize,
    pub downloads_progress: f64,
}

#[derive(Clone, Debug, Serialize)]
pub struct UiTab {
    pub id: u64,
    pub title: String,
    pub active: bool,
    pub loading: bool,
    pub pinned: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(s: &str) -> UiMessage {
        serde_json::from_str(s).unwrap()
    }

    #[test]
    fn parses_ui_actions_and_commands() {
        assert_eq!(
            parse(r#"{"cmd":"navigate","input":"exemplo.com"}"#),
            UiMessage::Ui(UiAction::Navigate {
                input: "exemplo.com".into()
            })
        );
        assert_eq!(
            parse(r#"{"cmd":"activate","id":3}"#),
            UiMessage::Ui(UiAction::Activate { id: 3 })
        );
        assert_eq!(
            parse(r#"{"cmd":"ui-height","px":200}"#),
            UiMessage::Ui(UiAction::UiHeight { px: 200.0 })
        );
        assert_eq!(parse(r#"{"cmd":"new-tab"}"#), UiMessage::Command(Command::NewTab));
        assert_eq!(parse(r#"{"cmd":"back"}"#), UiMessage::Command(Command::Back));
        assert_eq!(
            parse(r#"{"cmd":"control-response","ok":true,"choice":2}"#),
            UiMessage::Ui(UiAction::ControlResponse {
                ok: true,
                choice: Some(2),
                value: None
            })
        );
        assert!(serde_json::from_str::<UiMessage>(r#"{"cmd":"rm-rf"}"#).is_err());
    }

    #[test]
    fn state_uses_camel_case() {
        let json = serde_json::to_string(&UiState {
            can_back: true,
            ..Default::default()
        })
        .unwrap();
        assert!(json.contains(r#""canBack":true"#));
        assert!(json.contains(r#""displayUrl":"""#));
    }
}

fn one() -> i32 {
    1
}
