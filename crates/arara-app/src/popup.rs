//! Pop-ups pedidos pelo motor: lista de `<select>`, menu de contexto e
//! diálogos `alert`/`confirm`/`prompt`.
//!
//! O conteúdo é desenhado por uma webview dedicada (`arara://ui/popup.html`)
//! composta exatamente no retângulo calculado aqui. Este módulo só converte
//! controles do Servo em uma descrição serializável e aplica a resposta.

use serde::Serialize;
use servo::{
    ContextMenuAction, ContextMenuItem, EmbedderControl, SelectElementOptionOrOptgroup, SimpleDialog,
};

const ROW_H: f32 = 30.0;
const SEP_H: f32 = 9.0;
const LIST_PAD: f32 = 10.0;
const MAX_LIST_H: f32 = 420.0;
const MENU_W: f32 = 240.0;
const DIALOG_W: f32 = 440.0;
const DIALOG_H: f32 = 190.0;
const PROMPT_EXTRA_H: f32 = 42.0;

#[derive(Clone, Debug, Default, Serialize)]
pub struct PopupItem {
    pub label: String,
    pub enabled: bool,
    pub checked: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub separator: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub group: bool,
    /// Valor devolvido pela UI quando o item é escolhido.
    pub choice: usize,
}

#[derive(Clone, Debug, Serialize)]
pub struct PopupPayload {
    pub kind: &'static str,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub items: Vec<PopupItem>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub origin: String,
}

/// Retângulo em pixels CSS da janela.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CssRect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// De onde veio o pop-up.
// `EmbedderControl` é do Servo e grande; há no máximo um pop-up por vez.
#[allow(clippy::large_enum_variant)]
pub enum PopupSource {
    /// Controle pedido pela página (via motor).
    Engine(EmbedderControl),
    /// Menu do próprio navegador; cada `choice` é um comando.
    AppMenu(Vec<arara_core::Command>),
}

pub struct Popup {
    pub source: PopupSource,
    pub rect: CssRect,
    pub payload: PopupPayload,
    /// Para menus de contexto: ação de cada `choice`.
    actions: Vec<ContextMenuAction>,
}

/// Área disponível para conteúdo, em pixels CSS da janela.
#[derive(Clone, Copy, Debug)]
pub struct Viewport {
    pub width: f32,
    pub height: f32,
    pub content_top: f32,
    pub hidpi: f32,
}

impl Popup {
    /// Cria o pop-up para um controle. `None` para controles tratados de
    /// outra forma (seletor de arquivo, cor, IME).
    #[allow(clippy::result_large_err)] // devolve o controle intacto, sem cópia
    pub fn for_control(
        control: EmbedderControl,
        vp: Viewport,
        origin: String,
    ) -> Result<Self, EmbedderControl> {
        match &control {
            EmbedderControl::SelectElement(select) => {
                let selected = select.selected_options();
                let mut items = Vec::new();
                let push_option = |o: &servo::SelectElementOption, items: &mut Vec<PopupItem>| {
                    items.push(PopupItem {
                        label: o.label.clone(),
                        enabled: !o.is_disabled,
                        checked: selected.contains(&o.id),
                        choice: o.id,
                        ..Default::default()
                    })
                };
                for entry in select.options() {
                    match entry {
                        SelectElementOptionOrOptgroup::Option(o) => push_option(o, &mut items),
                        SelectElementOptionOrOptgroup::Optgroup { label, options } => {
                            items.push(PopupItem {
                                label: label.clone(),
                                group: true,
                                ..Default::default()
                            });
                            for o in options {
                                push_option(o, &mut items);
                            }
                        },
                    }
                }
                let anchor = to_css(select.position(), vp);
                let rect = place_list(anchor, anchor.w.max(160.0), list_height(&items), vp);
                let payload = PopupPayload {
                    kind: "select",
                    items,
                    message: String::new(),
                    value: None,
                    origin: String::new(),
                };
                Ok(Popup {
                    source: PopupSource::Engine(control),
                    rect,
                    payload,
                    actions: Vec::new(),
                })
            },
            EmbedderControl::ContextMenu(menu) => {
                let mut items = Vec::new();
                let mut actions = Vec::new();
                for item in menu.items() {
                    match item {
                        ContextMenuItem::Item {
                            label,
                            action,
                            enabled,
                        } => {
                            items.push(PopupItem {
                                label: translate_menu_label(*action, label),
                                enabled: *enabled,
                                choice: actions.len(),
                                ..Default::default()
                            });
                            actions.push(*action);
                        },
                        ContextMenuItem::Separator => items.push(PopupItem {
                            separator: true,
                            ..Default::default()
                        }),
                    }
                }
                let click = to_css(menu.position(), vp);
                let at = CssRect {
                    x: click.x,
                    y: click.y,
                    w: 0.0,
                    h: 0.0,
                };
                let rect = place_menu(at, MENU_W, list_height(&items), vp);
                let payload = PopupPayload {
                    kind: "menu",
                    items,
                    message: String::new(),
                    value: None,
                    origin: String::new(),
                };
                Ok(Popup {
                    source: PopupSource::Engine(control),
                    rect,
                    payload,
                    actions,
                })
            },
            EmbedderControl::SimpleDialog(dialog) => {
                let (kind, value) = match dialog {
                    SimpleDialog::Alert(_) => ("alert", None),
                    SimpleDialog::Confirm(_) => ("confirm", None),
                    SimpleDialog::Prompt(p) => ("prompt", Some(p.current_value().to_owned())),
                };
                let h = DIALOG_H + if kind == "prompt" { PROMPT_EXTRA_H } else { 0.0 };
                let w = DIALOG_W.min(vp.width - 16.0);
                let rect = CssRect {
                    x: ((vp.width - w) / 2.0).max(0.0),
                    y: vp.content_top + 8.0,
                    w,
                    h,
                };
                let payload = PopupPayload {
                    kind,
                    items: Vec::new(),
                    message: dialog.message().to_owned(),
                    value,
                    origin,
                };
                Ok(Popup {
                    source: PopupSource::Engine(control),
                    rect,
                    payload,
                    actions: Vec::new(),
                })
            },
            _ => Err(control),
        }
    }

    /// Menu principal do navegador (botão ☰), ancorado no canto direito da barra.
    pub fn app_menu(
        entries: &[(&str, Option<arara_core::Command>)],
        anchor_right: f32,
        vp: Viewport,
    ) -> Self {
        let mut items = Vec::new();
        let mut commands = Vec::new();
        for (label, command) in entries {
            match command {
                Some(cmd) => {
                    items.push(PopupItem {
                        label: (*label).to_owned(),
                        enabled: true,
                        choice: commands.len(),
                        ..Default::default()
                    });
                    commands.push(cmd.clone());
                },
                None => items.push(PopupItem {
                    separator: true,
                    ..Default::default()
                }),
            }
        }
        let h = list_height(&items);
        let x = (anchor_right - MENU_W).max(0.0);
        let rect = place_menu(
            CssRect {
                x,
                y: vp.content_top - 4.0,
                w: 0.0,
                h: 0.0,
            },
            MENU_W,
            h,
            vp,
        );
        let payload = PopupPayload {
            kind: "menu",
            items,
            message: String::new(),
            value: None,
            origin: String::new(),
        };
        Popup {
            source: PopupSource::AppMenu(commands),
            rect,
            payload,
            actions: Vec::new(),
        }
    }

    pub fn id(&self) -> Option<servo::EmbedderControlId> {
        match &self.source {
            PopupSource::Engine(control) => Some(control.id()),
            PopupSource::AppMenu(_) => None,
        }
    }

    /// Diálogos e o menu do navegador recebem o foco do teclado; `<select>` e
    /// menus de contexto não (a página fecharia o controle ao perder o foco).
    pub fn takes_focus(&self) -> bool {
        match &self.source {
            PopupSource::AppMenu(_) => true,
            PopupSource::Engine(control) => matches!(control, EmbedderControl::SimpleDialog(_)),
        }
    }

    /// Modal: só diálogos bloqueiam interação fora do pop-up.
    pub fn is_modal(&self) -> bool {
        matches!(self.source, PopupSource::Engine(EmbedderControl::SimpleDialog(_)))
    }

    /// Aplica a resposta do usuário e consome o pop-up. Para o menu do
    /// navegador, devolve o comando escolhido.
    pub fn respond(
        self,
        ok: bool,
        choice: Option<usize>,
        value: Option<String>,
    ) -> Option<arara_core::Command> {
        let control = match self.source {
            PopupSource::AppMenu(commands) => {
                return choice.filter(|_| ok).and_then(|c| commands.get(c).cloned());
            },
            PopupSource::Engine(control) => control,
        };
        match control {
            EmbedderControl::SelectElement(mut select) => {
                if ok && let Some(id) = choice {
                    select.select(vec![id]);
                }
                select.submit();
            },
            EmbedderControl::ContextMenu(menu) => {
                match choice.filter(|_| ok).and_then(|c| self.actions.get(c).copied()) {
                    Some(action) => menu.select(action),
                    None => menu.dismiss(),
                }
            },
            EmbedderControl::SimpleDialog(dialog) => match dialog {
                SimpleDialog::Alert(a) => a.confirm(),
                SimpleDialog::Confirm(c) => {
                    if ok {
                        c.confirm()
                    } else {
                        c.dismiss()
                    }
                },
                SimpleDialog::Prompt(mut p) => {
                    if ok {
                        if let Some(v) = value {
                            p.set_current_value(&v);
                        }
                        p.confirm()
                    } else {
                        p.dismiss()
                    }
                },
            },
            // Outros controles são respondidos por padrão ao serem descartados.
            other => drop(other),
        }
        None
    }
}

fn to_css(rect: servo::DeviceIntRect, vp: Viewport) -> CssRect {
    let s = vp.hidpi.max(0.1);
    CssRect {
        x: rect.min.x as f32 / s,
        y: rect.min.y as f32 / s + vp.content_top,
        w: rect.width() as f32 / s,
        h: rect.height() as f32 / s,
    }
}

fn list_height(items: &[PopupItem]) -> f32 {
    let h: f32 = items
        .iter()
        .map(|i| if i.separator { SEP_H } else { ROW_H })
        .sum();
    (h + LIST_PAD).min(MAX_LIST_H)
}

/// Lista abaixo do elemento; se não couber, acima. Sempre dentro da janela.
fn place_list(anchor: CssRect, w: f32, h: f32, vp: Viewport) -> CssRect {
    let w = w.min(vp.width - 8.0);
    let x = anchor.x.clamp(0.0, (vp.width - w).max(0.0));
    let below = anchor.y + anchor.h;
    let y = if below + h <= vp.height || anchor.y - h < vp.content_top {
        below.min((vp.height - h).max(vp.content_top))
    } else {
        anchor.y - h
    };
    CssRect {
        x,
        y,
        w,
        h: h.min(vp.height - vp.content_top),
    }
}

/// Menu no ponto do clique, deslocado para dentro da janela se necessário.
fn place_menu(at: CssRect, w: f32, h: f32, vp: Viewport) -> CssRect {
    let w = w.min(vp.width - 8.0);
    let x = if at.x + w > vp.width {
        (at.x - w).max(0.0)
    } else {
        at.x
    };
    let y = if at.y + h > vp.height {
        (at.y - h).max(vp.content_top)
    } else {
        at.y
    };
    CssRect {
        x,
        y,
        w,
        h: h.min(vp.height - vp.content_top),
    }
}

fn translate_menu_label(action: ContextMenuAction, original: &str) -> String {
    use ContextMenuAction::*;
    let pt = match action {
        GoBack => "Voltar",
        GoForward => "Avançar",
        Reload => "Recarregar",
        CopyLink => "Copiar endereço do link",
        OpenLinkInNewWebView => "Abrir link em nova aba",
        CopyImageLink => "Copiar endereço da imagem",
        OpenImageInNewView => "Abrir imagem em nova aba",
        Cut => "Recortar",
        Copy => "Copiar",
        Paste => "Colar",
        SelectAll => "Selecionar tudo",
        #[allow(unreachable_patterns)]
        _ => return original.to_owned(),
    };
    pt.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vp() -> Viewport {
        Viewport {
            width: 1000.0,
            height: 700.0,
            content_top: 84.0,
            hidpi: 2.0,
        }
    }

    #[test]
    fn list_opens_below_or_flips_above() {
        let anchor = CssRect {
            x: 100.0,
            y: 200.0,
            w: 180.0,
            h: 24.0,
        };
        let r = place_list(anchor, 180.0, 150.0, vp());
        assert_eq!((r.x, r.y), (100.0, 224.0));
        let low = CssRect { y: 650.0, ..anchor };
        let r = place_list(low, 180.0, 150.0, vp());
        assert_eq!(r.y, 500.0);
    }

    #[test]
    fn list_stays_inside_window_horizontally() {
        let anchor = CssRect {
            x: 950.0,
            y: 200.0,
            w: 180.0,
            h: 24.0,
        };
        let r = place_list(anchor, 180.0, 100.0, vp());
        assert!(r.x + r.w <= 1000.0);
    }

    #[test]
    fn menu_flips_at_edges() {
        let r = place_menu(
            CssRect {
                x: 900.0,
                y: 650.0,
                w: 0.0,
                h: 0.0,
            },
            240.0,
            200.0,
            vp(),
        );
        assert_eq!((r.x, r.y), (660.0, 450.0));
    }

    #[test]
    fn list_height_is_capped() {
        let items = vec![PopupItem::default(); 100];
        assert_eq!(list_height(&items), MAX_LIST_H);
    }

    #[test]
    fn device_to_css() {
        let rect = servo::DeviceIntRect::new(
            servo::DeviceIntPoint::new(200, 100),
            servo::DeviceIntPoint::new(400, 140),
        );
        let css = to_css(rect, vp());
        assert_eq!(
            css,
            CssRect {
                x: 100.0,
                y: 134.0,
                w: 100.0,
                h: 20.0
            }
        );
    }
}
