//! Physical input injection (mouse/keyboard) — a thin wrapper over enigo.
//!
//! Boundary: it only "delivers events into the current desktop session" — no element
//! resolution, no permissions (permissions live in `core::permission`, element location
//! in `backend`). Every entry point builds a fresh `Enigo` on the blocking pool (the
//! type is tied to thread stop-the-world and must not be reused across awaits) and keeps
//! a cancellable drag path. On Linux, a missing X11/XWayland session is an explicit
//! error — never a silent no-op.

use std::time::Duration;

use enigo::{Axis, Button, Coordinate, Direction, Enigo, Key, Keyboard, Mouse, Settings};
use tokio_util::sync::CancellationToken;

use crate::ierr;

/// Mouse button for a click.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ButtonKind {
    /// Left button
    Left,
    /// Right button
    Right,
}

/// A parsed key combo: modifiers pressed in order, main key clicked, modifiers released in reverse.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct KeyCombo {
    /// Modifiers (press order = this order)
    pub modifiers: Vec<Key>,
    /// Main key
    pub key: Key,
    /// Normalized readable label (e.g. `ctrl+shift+s`), used in result messages
    pub label: String,
}

/// Unified message for input-injection failures.
fn input_err(e: impl std::fmt::Display) -> String {
    ierr!("输入注入失败: {}", "Input injection failed: {}", e)
}

/// Build an `Enigo` instance (the caller must run it on a blocking thread; Linux checks DISPLAY first).
fn new_enigo() -> Result<Enigo, String> {
    #[cfg(target_os = "linux")]
    if std::env::var_os("DISPLAY").is_none() {
        return Err(ierr!(
            "当前会话没有 X11/XWayland DISPLAY，无法注入鼠标/键盘；可改用 ref 动作（无障碍接口）或切换到 X11 会话",
            "No X11/XWayland DISPLAY in this session; mouse/keyboard injection is unavailable. Use ref actions (accessibility interfaces) or an X11 session"
        ));
    }
    Enigo::new(&Settings::default()).map_err(input_err)
}

/// Map `ButtonKind` to enigo's mouse button.
fn map_button(button: ButtonKind) -> Button {
    match button {
        ButtonKind::Left => Button::Left,
        ButtonKind::Right => Button::Right,
    }
}

/// Single/double click (`count` = 1 or 2), 60 ms apart.
pub(crate) async fn click(x: i32, y: i32, button: ButtonKind, count: u8) -> Result<(), String> {
    tokio::task::spawn_blocking(move || -> Result<(), String> {
        let mut enigo = new_enigo()?;
        enigo.move_mouse(x, y, Coordinate::Abs).map_err(input_err)?;
        let button = map_button(button);
        for index in 0..count.max(1) {
            if index > 0 {
                std::thread::sleep(Duration::from_millis(60));
            }
            enigo.button(button, Direction::Click).map_err(input_err)?;
        }
        Ok(())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Move the cursor to absolute coordinates.
pub(crate) async fn move_to(x: i32, y: i32) -> Result<(), String> {
    tokio::task::spawn_blocking(move || -> Result<(), String> {
        let mut enigo = new_enigo()?;
        enigo.move_mouse(x, y, Coordinate::Abs).map_err(input_err)?;
        Ok(())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Drag: press → 10 interpolated moves (15 ms/step) → release; cancellation checked at every step.
pub(crate) async fn drag(
    from: (i32, i32),
    to: (i32, i32),
    token: &CancellationToken,
) -> Result<(), String> {
    let token = token.clone();
    tokio::task::spawn_blocking(move || -> Result<(), String> {
        let mut enigo = new_enigo()?;
        enigo
            .move_mouse(from.0, from.1, Coordinate::Abs)
            .map_err(input_err)?;
        enigo
            .button(Button::Left, Direction::Press)
            .map_err(input_err)?;
        let release = |enigo: &mut Enigo| -> Result<(), String> {
            enigo
                .button(Button::Left, Direction::Release)
                .map_err(input_err)
        };
        for step in 1..=10 {
            if token.is_cancelled() {
                let _ = release(&mut enigo);
                return Err(ierr!("操作已取消", "cancelled"));
            }
            let x = from.0 + (to.0 - from.0) * step / 10;
            let y = from.1 + (to.1 - from.1) * step / 10;
            if let Err(e) = enigo.move_mouse(x, y, Coordinate::Abs) {
                let _ = release(&mut enigo);
                return Err(input_err(e));
            }
            std::thread::sleep(Duration::from_millis(15));
        }
        release(&mut enigo)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Scroll the wheel: positive means up (enigo's semantics is positive-down, so negate uniformly here).
pub(crate) async fn scroll(x: i32, y: i32, amount: i32) -> Result<(), String> {
    tokio::task::spawn_blocking(move || -> Result<(), String> {
        let mut enigo = new_enigo()?;
        enigo.move_mouse(x, y, Coordinate::Abs).map_err(input_err)?;
        enigo.scroll(-amount, Axis::Vertical).map_err(input_err)?;
        Ok(())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Type text (Unicode key events).
///
/// Physical typing goes through the current input method: when the IME is in a
/// CJK composition state, injected characters may be rewritten by it (observed:
/// Win11 Notepad + Microsoft Pinyin collapses the whole text into one character).
/// Typing with an element ref should therefore prefer the accessibility path
/// (clipboard paste on Windows, EditableText on Linux); this function is only
/// the fallback when no ref is available.
pub(crate) async fn type_text(text: &str) -> Result<(), String> {
    let text = text.to_string();
    tokio::task::spawn_blocking(move || -> Result<(), String> {
        let mut enigo = new_enigo()?;
        enigo.text(&text).map_err(input_err)?;
        Ok(())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Send a key combo: modifiers pressed in order → main key clicked → modifiers released in reverse (30 ms gaps).
///
/// On failure at any step, already-pressed modifiers are released first to avoid leaving them stuck.
pub(crate) async fn press_keys(combo: &KeyCombo) -> Result<(), String> {
    let combo = combo.clone();
    tokio::task::spawn_blocking(move || -> Result<(), String> {
        let mut enigo = new_enigo()?;
        let mut pressed = 0usize;
        let release_all = |enigo: &mut Enigo, pressed: usize| {
            for modifier in combo.modifiers[..pressed].iter().rev() {
                let _ = enigo.key(*modifier, Direction::Release);
            }
        };
        for modifier in &combo.modifiers {
            if let Err(e) = enigo.key(*modifier, Direction::Press) {
                release_all(&mut enigo, pressed);
                return Err(input_err(e));
            }
            pressed += 1;
            std::thread::sleep(Duration::from_millis(30));
        }
        let result = enigo.key(combo.key, Direction::Click);
        release_all(&mut enigo, pressed);
        result.map_err(input_err)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Current cursor position (used when `scroll` gets no landing point).
pub(crate) async fn cursor_position() -> Result<(i32, i32), String> {
    tokio::task::spawn_blocking(move || -> Result<(i32, i32), String> {
        let enigo = new_enigo()?;
        enigo.location().map_err(input_err)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Readable label of a key combo (for result messages).
pub(crate) fn combo_label(combo: &KeyCombo) -> String {
    combo.label.clone()
}

/// Parse key combos of the form `ctrl+shift+s` / `alt+tab` / `enter` / `f12`.
///
/// The last token is the main key; preceding tokens must be modifiers.
/// Single-character tokens map to `Key::Unicode` (case preserved).
/// enigo provides only F1–F20; `f21`–`f24` are reported as unknown keys.
pub(crate) fn parse_key_combo(spec: &str) -> Result<KeyCombo, String> {
    let unknown = |token: &str| ierr!("未知按键: {}", "Unknown key: {}", token);
    let tokens: Vec<&str> = spec.split('+').map(str::trim).collect();
    if tokens.is_empty() || tokens.iter().any(|t| t.is_empty()) {
        return Err(ierr!("未知按键: {}", "Unknown key: {}", spec));
    }
    let (key_token, modifier_tokens) = tokens.split_last().expect("非空 token 列表");
    let mut modifiers: Vec<Key> = Vec::new();
    let mut labels: Vec<String> = Vec::new();
    for token in modifier_tokens {
        let lower = token.to_lowercase();
        let modifier = match lower.as_str() {
            "ctrl" | "control" => Key::LControl,
            "shift" => Key::Shift,
            "alt" | "option" => Key::Alt,
            "meta" | "win" | "windows" | "super" | "cmd" | "command" => Key::Meta,
            _ => return Err(ierr!("未知修饰键: {}", "Unknown modifier: {}", token)),
        };
        if modifiers.contains(&modifier) {
            return Err(ierr!("修饰键重复: {}", "Duplicate modifier: {}", token));
        }
        modifiers.push(modifier);
        labels.push(lower);
    }

    let lower_key = key_token.to_lowercase();
    let key = match lower_key.as_str() {
        "enter" | "return" => Key::Return,
        "esc" | "escape" => Key::Escape,
        "tab" => Key::Tab,
        "space" => Key::Space,
        "backspace" => Key::Backspace,
        "delete" | "del" => Key::Delete,
        // macOS keyboards have no Insert/PrintScreen key (enigo omits both
        // variants there); report them instead of mapping to an unrelated key.
        #[cfg(target_os = "macos")]
        "insert" | "printscreen" => {
            return Err(ierr!(
                "macOS 没有 Insert/PrintScreen 键，截图可用 cmd+shift+3",
                "macOS has no Insert/PrintScreen key; use cmd+shift+3 for screenshots"
            ));
        }
        #[cfg(not(target_os = "macos"))]
        "insert" => Key::Insert,
        "home" => Key::Home,
        "end" => Key::End,
        "pageup" | "pgup" => Key::PageUp,
        "pagedown" | "pgdn" => Key::PageDown,
        "up" | "arrowup" => Key::UpArrow,
        "down" | "arrowdown" => Key::DownArrow,
        "left" | "arrowleft" => Key::LeftArrow,
        "right" | "arrowright" => Key::RightArrow,
        "capslock" => Key::CapsLock,
        #[cfg(not(target_os = "macos"))]
        "printscreen" => Key::PrintScr,
        other => {
            if let Some(function) = parse_function_key(other) {
                function
            } else {
                let mut chars = key_token.chars();
                match (chars.next(), chars.next()) {
                    (Some(ch), None) => Key::Unicode(ch),
                    _ => return Err(unknown(key_token)),
                }
            }
        }
    };
    labels.push(lower_key);
    Ok(KeyCombo {
        modifiers,
        key,
        label: labels.join("+"),
    })
}

/// `f1`–`f20` → `Key::F*` (enigo has no F21–F24).
fn parse_function_key(token: &str) -> Option<Key> {
    let digits = token.strip_prefix('f')?;
    let number: usize = digits.parse().ok()?;
    Some(match number {
        1 => Key::F1,
        2 => Key::F2,
        3 => Key::F3,
        4 => Key::F4,
        5 => Key::F5,
        6 => Key::F6,
        7 => Key::F7,
        8 => Key::F8,
        9 => Key::F9,
        10 => Key::F10,
        11 => Key::F11,
        12 => Key::F12,
        13 => Key::F13,
        14 => Key::F14,
        15 => Key::F15,
        16 => Key::F16,
        17 => Key::F17,
        18 => Key::F18,
        19 => Key::F19,
        20 => Key::F20,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_ctrl_shift_s() {
        let combo = parse_key_combo("ctrl+shift+s").unwrap();
        assert_eq!(combo.modifiers, vec![Key::LControl, Key::Shift]);
        assert_eq!(combo.key, Key::Unicode('s'));
        assert_eq!(combo.label, "ctrl+shift+s");
    }

    #[test]
    fn parse_named_keys() {
        assert_eq!(parse_key_combo("enter").unwrap().key, Key::Return);
        assert_eq!(parse_key_combo("f12").unwrap().key, Key::F12);
        let tab = parse_key_combo("alt+tab").unwrap();
        assert_eq!(tab.modifiers, vec![Key::Alt]);
        assert_eq!(tab.key, Key::Tab);
        assert_eq!(parse_key_combo("pgdn").unwrap().key, Key::PageDown);
        assert_eq!(parse_key_combo("cmd+c").unwrap().modifiers, vec![Key::Meta]);
    }

    #[test]
    fn parse_rejects_unknown_key() {
        assert!(parse_key_combo("ctrl+nope").is_err());
        assert!(parse_key_combo("hyper+a").is_err());
        assert!(parse_key_combo("f21").is_err());
        assert!(parse_key_combo("ctrl+").is_err());
        assert!(parse_key_combo("").is_err());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn parse_rejects_pc_only_keys() {
        assert!(parse_key_combo("insert").is_err());
        assert!(parse_key_combo("printscreen").is_err());
    }

    #[test]
    fn parse_is_case_insensitive() {
        let upper = parse_key_combo("CTRL+ENTER").unwrap();
        let lower = parse_key_combo("ctrl+enter").unwrap();
        assert_eq!(upper.modifiers, lower.modifiers);
        assert_eq!(upper.key, lower.key);
        // Single-character keys keep their case (an uppercase letter is given explicitly
        // by the model; shift is only pressed when the model asks for it)
        assert_eq!(parse_key_combo("ctrl+A").unwrap().key, Key::Unicode('A'));
    }
}
