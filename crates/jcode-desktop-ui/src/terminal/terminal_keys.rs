use gpui::{Modifiers, MouseButton};

#[path = "input_bytes.rs"]
mod input_bytes;
pub(super) use input_bytes::{key_bytes, paste_bytes};

pub(super) fn mouse_button(button: MouseButton, m: Modifiers) -> u8 {
    let code = match button {
        MouseButton::Left => 0,
        MouseButton::Middle => 1,
        MouseButton::Right => 2,
        _ => 3,
    };
    code | mouse_modifiers(m)
}

pub(super) fn mouse_modifiers(m: Modifiers) -> u8 {
    (if m.shift { 4 } else { 0 }) | (if m.alt { 8 } else { 0 }) | (if m.control { 16 } else { 0 })
}

/// Temporary compatibility with executable hosts predating engine-owned replies.
/// This handles *complete engine responses*, not shell escape-sequence parsing.
/// The old host answers primary DA, Kitty flags, XTVERSION, OSC11 and two XTGETTCAP
/// probes. Everything else (notably cursor position and graphics ACKs) passes.
pub(super) fn without_legacy_host_replies(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut start = 0;
    while start < bytes.len() {
        let tail = &bytes[start..];
        let end = if tail.starts_with(b"\x1b[") {
            tail.iter()
                .enumerate()
                .skip(2)
                .find(|(_, b)| (0x40..=0x7e).contains(*b))
                .map(|(i, _)| i + 1)
        } else if tail.starts_with(b"\x1bP")
            || tail.starts_with(b"\x1b]")
            || tail.starts_with(b"\x1b_")
        {
            tail.windows(2)
                .position(|w| w == b"\x1b\\")
                .map(|i| i + 2)
                .or_else(|| tail.iter().position(|b| *b == 7).map(|i| i + 1))
        } else {
            Some(1)
        }
        .unwrap_or(tail.len());
        let response = &tail[..end];
        let legacy = (response.starts_with(b"\x1b[?")
            && matches!(response.last(), Some(b'c' | b'u')))
            || response.starts_with(b"\x1bP>|")
            || response.starts_with(b"\x1b]11;")
            || ((response.starts_with(b"\x1bP0+r") || response.starts_with(b"\x1bP1+r"))
                && [b"696e646e".as_slice(), b"71756572792d6f732d6e616d65"]
                    .iter()
                    .any(|cap| response.windows(cap.len()).any(|w| w == *cap)));
        if !legacy {
            out.extend_from_slice(response);
        }
        start += end;
    }
    out
}
