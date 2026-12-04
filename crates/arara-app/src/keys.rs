//! Conversão de eventos de teclado do winit para o formato DOM usado pelo Servo.

use std::str::FromStr;

use servo::{Code, Key, KeyState, Location, Modifiers, NamedKey};
use winit::event::{ElementState, KeyEvent};
use winit::keyboard::{Key as WKey, KeyLocation, ModifiersState, NamedKey as WNamedKey, PhysicalKey};

pub fn to_dom_key(key: &WKey) -> Key {
    match key {
        WKey::Character(s) => Key::Character(s.to_string()),
        WKey::Named(WNamedKey::Space) => Key::Character(" ".into()),
        // Os nomes do winit seguem a especificação "UI Events KeyboardEvent key Values".
        WKey::Named(named) => {
            Key::from_str(&format!("{named:?}")).unwrap_or(Key::Named(NamedKey::Unidentified))
        },
        _ => Key::Named(NamedKey::Unidentified),
    }
}

pub fn to_dom_modifiers(m: ModifiersState) -> Modifiers {
    let mut out = Modifiers::empty();
    out.set(Modifiers::SHIFT, m.shift_key());
    out.set(Modifiers::CONTROL, m.control_key());
    out.set(Modifiers::ALT, m.alt_key());
    out.set(Modifiers::META, m.super_key());
    out
}

pub fn to_keyboard_event(event: &KeyEvent, modifiers: ModifiersState) -> servo::KeyboardEvent {
    let code = match event.physical_key {
        // Os nomes do winit (`KeyA`, `Digit1`, `ArrowLeft`…) são os códigos DOM.
        PhysicalKey::Code(code) => Code::from_str(&format!("{code:?}")).unwrap_or(Code::Unidentified),
        PhysicalKey::Unidentified(_) => Code::Unidentified,
    };
    let location = match event.location {
        KeyLocation::Standard => Location::Standard,
        KeyLocation::Left => Location::Left,
        KeyLocation::Right => Location::Right,
        KeyLocation::Numpad => Location::Numpad,
    };
    let state = match event.state {
        ElementState::Pressed => KeyState::Down,
        ElementState::Released => KeyState::Up,
    };
    servo::KeyboardEvent::new(keyboard_types::KeyboardEvent {
        state,
        key: to_dom_key(&event.logical_key),
        code,
        location,
        modifiers: to_dom_modifiers(modifiers),
        repeat: event.repeat,
        is_composing: false,
    })
}

/// Nome curto e minúsculo da tecla, usado pela tabela de atalhos.
pub fn shortcut_key_name(key: &WKey) -> String {
    match key {
        WKey::Character(s) => s.to_lowercase(),
        WKey::Named(named) => format!("{named:?}").to_lowercase(),
        _ => String::new(),
    }
}

/// Tecla "primária" dos atalhos: Cmd no macOS, Ctrl nos demais sistemas.
pub fn primary_modifier(m: ModifiersState) -> bool {
    if cfg!(target_os = "macos") {
        m.super_key()
    } else {
        m.control_key()
    }
}
