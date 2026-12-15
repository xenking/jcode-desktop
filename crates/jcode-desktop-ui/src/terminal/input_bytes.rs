//! Translate GPUI events to Handterm's window-system-independent keyboard API.
use gpui::Keystroke;
use handterm_common::{
    input::{Key, KeyEventKind, ModifiersState, NamedKey, key_to_bytes},
    terminal::{KITTY_KBD_REPORT_ALL, Terminal},
};

pub(crate) fn key_bytes(
    key: &Keystroke,
    terminal: &Terminal,
    released: bool,
    held: bool,
) -> Option<Vec<u8>> {
    let m = key.modifiers;
    // Workspace shortcuts and clipboard actions must never become PTY input.
    if m.platform
        || m.function
        || (m.control
            && !m.alt
            && (key.key == "r" || (m.shift && matches!(key.key.as_str(), "c" | "v"))))
        || (m.shift && key.key == "insert")
    {
        return None;
    }
    let named = match key.key.as_str() {
        "enter" => Some(NamedKey::Enter),
        "escape" => Some(NamedKey::Escape),
        "backspace" => Some(NamedKey::Backspace),
        "tab" => Some(NamedKey::Tab),
        "up" => Some(NamedKey::ArrowUp),
        "down" => Some(NamedKey::ArrowDown),
        "left" => Some(NamedKey::ArrowLeft),
        "right" => Some(NamedKey::ArrowRight),
        "home" => Some(NamedKey::Home),
        "end" => Some(NamedKey::End),
        "pageup" => Some(NamedKey::PageUp),
        "pagedown" => Some(NamedKey::PageDown),
        "insert" => Some(NamedKey::Insert),
        "delete" => Some(NamedKey::Delete),
        "f1" => Some(NamedKey::F1),
        "f2" => Some(NamedKey::F2),
        "f3" => Some(NamedKey::F3),
        "f4" => Some(NamedKey::F4),
        "f5" => Some(NamedKey::F5),
        "f6" => Some(NamedKey::F6),
        "f7" => Some(NamedKey::F7),
        "f8" => Some(NamedKey::F8),
        "f9" => Some(NamedKey::F9),
        "f10" => Some(NamedKey::F10),
        "f11" => Some(NamedKey::F11),
        "f12" => Some(NamedKey::F12),
        _ => None,
    };
    let logical = if let Some(named) = named {
        Key::Named(named)
    } else {
        // Normal text arrives through GPUI's IME commit path, not both paths.
        if !m.control
            && !m.alt
            && key.key_char.is_some()
            && terminal.kitty_keyboard_flags() & KITTY_KBD_REPORT_ALL == 0
        {
            return None;
        }
        let text = if key.key == "space" {
            " "
        } else {
            key.key.as_str()
        };
        if text.chars().count() != 1 {
            return None;
        }
        Key::Character(text.into())
    };
    let mut modifiers = ModifiersState::default();
    if m.control {
        modifiers = modifiers | ModifiersState::CONTROL;
    }
    if m.alt {
        modifiers = modifiers | ModifiersState::ALT;
    }
    if m.shift {
        modifiers = modifiers | ModifiersState::SHIFT;
    }
    key_to_bytes(
        &logical,
        key.key_char.as_deref(),
        None,
        terminal.application_cursor_keys,
        modifiers,
        terminal.kitty_keyboard_flags(),
        if released {
            KeyEventKind::Release
        } else if held {
            KeyEventKind::Repeat
        } else {
            KeyEventKind::Press
        },
    )
}

pub(crate) fn paste_bytes(text: &str, bracketed: bool) -> Vec<u8> {
    // ESC in pasted text must not terminate bracketed paste and execute the rest.
    let text = text
        .replace('\x1b', "")
        .replace("\r\n", "\n")
        .replace('\r', "\n");
    if bracketed {
        format!("\x1b[200~{text}\x1b[201~").into_bytes()
    } else {
        text.replace('\n', "\r").into_bytes()
    }
}
