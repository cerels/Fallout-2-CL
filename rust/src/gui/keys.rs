//! Slint key event -> DIK (`DirectInput` scan code) for the key-binding control. Slint reports
//! a key as the text it types (`"a"`, `"!"`) or, for special keys, a private-use character
//! from `slint::platform::Key`. `backend::keys` only holds the DIK tables themselves, which
//! have nothing to do with how this toolkit reports keys, so this mapping lives here.

use slint::SharedString;
use slint::platform::Key;

/// DIK code for a key, or `None` for keys the binder doesn't capture (numpad-specific keys,
/// media keys, ...). Shifted symbols map back to their unshifted key on a US layout, since
/// the engine binds physical keys, not characters.
pub fn to_dik(text: &str) -> Option<i32> {
    let mut chars = text.chars();
    let (Some(c), None) = (chars.next(), chars.next()) else { return None };
    if let Some(code) = special_key(c) {
        return Some(code);
    }
    let code = match c.to_ascii_lowercase() {
        '1' | '!' => 2,
        '2' | '@' => 3,
        '3' | '#' => 4,
        '4' | '$' => 5,
        '5' | '%' => 6,
        '6' | '^' => 7,
        '7' | '&' => 8,
        '8' | '*' => 9,
        '9' | '(' => 10,
        '0' | ')' => 11,
        '-' | '_' => 12,
        '=' | '+' => 13,
        'q' => 16,
        'w' => 17,
        'e' => 18,
        'r' => 19,
        't' => 20,
        'y' => 21,
        'u' => 22,
        'i' => 23,
        'o' => 24,
        'p' => 25,
        '[' | '{' => 26,
        ']' | '}' => 27,
        'a' => 30,
        's' => 31,
        'd' => 32,
        'f' => 33,
        'g' => 34,
        'h' => 35,
        'j' => 36,
        'k' => 37,
        'l' => 38,
        ';' | ':' => 39,
        '\'' | '"' => 40,
        '`' | '~' => 41,
        '\\' | '|' => 43,
        'z' => 44,
        'x' => 45,
        'c' => 46,
        'v' => 47,
        'b' => 48,
        'n' => 49,
        'm' => 50,
        ',' | '<' => 51,
        '.' | '>' => 52,
        '/' | '?' => 53,
        ' ' => 57,
        _ => return None,
    };
    Some(code)
}

/// Special keys Slint reports as `Key` characters.
fn special_key(c: char) -> Option<i32> {
    let table: [(Key, i32); 26] = [
        (Key::Escape, 1),
        (Key::Backspace, 14),
        (Key::Tab, 15),
        (Key::Return, 28),
        (Key::F1, 59),
        (Key::F2, 60),
        (Key::F3, 61),
        (Key::F4, 62),
        (Key::F5, 63),
        (Key::F6, 64),
        (Key::F7, 65),
        (Key::F8, 66),
        (Key::F9, 67),
        (Key::F10, 68),
        (Key::F11, 87),
        (Key::F12, 88),
        (Key::Home, 199),
        (Key::UpArrow, 200),
        (Key::PageUp, 201),
        (Key::LeftArrow, 203),
        (Key::RightArrow, 205),
        (Key::End, 207),
        (Key::DownArrow, 208),
        (Key::PageDown, 209),
        (Key::Insert, 210),
        (Key::Delete, 211),
    ];
    table.iter().find(|(key, _)| char::from(*key) == c).map(|(_, code)| *code)
}

/// Whether the reported key is Delete, which clears a binding rather than setting it.
pub fn is_delete(text: &str) -> bool {
    SharedString::from(Key::Delete) == text
}

/// DIK modifier code for whichever modifier is held (Ctrl, then Alt, then Shift - the old
/// Qt build's priority), or `None`.
pub fn modifier_dik(ctrl: bool, alt: bool, shift: bool) -> Option<i32> {
    if ctrl {
        Some(29)
    } else if alt {
        Some(56)
    } else if shift {
        Some(42)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_letters_digits_and_shifted_symbols() {
        assert_eq!(to_dik("a"), Some(30));
        assert_eq!(to_dik("A"), Some(30));
        assert_eq!(to_dik("1"), Some(2));
        assert_eq!(to_dik("!"), Some(2));
        assert_eq!(to_dik(" "), Some(57));
    }

    #[test]
    fn maps_special_keys() {
        assert_eq!(to_dik(&SharedString::from(Key::F1)), Some(59));
        assert_eq!(to_dik(&SharedString::from(Key::UpArrow)), Some(200));
        assert!(is_delete(&SharedString::from(Key::Delete)));
    }

    #[test]
    fn ignores_unknown_keys() {
        assert_eq!(to_dik("é"), None);
        assert_eq!(to_dik(""), None);
        assert_eq!(to_dik("ab"), None);
    }

    #[test]
    fn modifier_priority_is_ctrl_alt_shift() {
        assert_eq!(modifier_dik(true, true, true), Some(29));
        assert_eq!(modifier_dik(false, true, true), Some(56));
        assert_eq!(modifier_dik(false, false, true), Some(42));
        assert_eq!(modifier_dik(false, false, false), None);
    }
}
