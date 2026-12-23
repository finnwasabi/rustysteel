//! Global hotkeys written as text, such as `Ctrl+Shift+F9`.
use windows::Win32::UI::Input::KeyboardAndMouse::{HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN};

pub fn parse(text: &str) -> Option<(HOT_KEY_MODIFIERS, u32)> {
    let mut mods = MOD_NOREPEAT;
    let mut key = None;
    for part in text.split('+').map(|p| p.trim().to_ascii_lowercase()) {
        match part.as_str() {
            "ctrl" => mods |= MOD_CONTROL,
            "alt" => mods |= MOD_ALT,
            "shift" => mods |= MOD_SHIFT,
            "win" => mods |= MOD_WIN,
            p if key.is_none() => key = Some(code(p)?),
            _ => return None,
        }
    }
    Some((mods, key?))
}

fn code(p: &str) -> Option<u32> {
    if let Some(n) = p.strip_prefix('f').and_then(|n| n.parse::<u32>().ok()) {
        return (1..=24).contains(&n).then_some(0x6f + n);
    }
    let c = *p.as_bytes().first()?;
    if p.len() == 1 && c.is_ascii_alphanumeric() {
        return Some(c.to_ascii_uppercase() as u32);
    }
    Some(match p {
        "insert" => 0x2d,
        "delete" => 0x2e,
        "home" => 0x24,
        "end" => 0x23,
        "pageup" => 0x21,
        "pagedown" => 0x22,
        "pause" => 0x13,
        "printscreen" => 0x2c,
        "arrowleft" => 0x25,
        "arrowup" => 0x26,
        "arrowright" => 0x27,
        "arrowdown" => 0x28,
        "semicolon" => 0xba,
        "equal" => 0xbb,
        "comma" => 0xbc,
        "minus" => 0xbd,
        "period" => 0xbe,
        "slash" => 0xbf,
        "backquote" => 0xc0,
        "bracketleft" => 0xdb,
        "backslash" => 0xdc,
        "bracketright" => 0xdd,
        "quote" => 0xde,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses() {
        assert_eq!(parse("Alt+F9"), Some((MOD_NOREPEAT | MOD_ALT, 0x78)));
        assert_eq!(parse("ctrl + shift + S"), Some((MOD_NOREPEAT | MOD_CONTROL | MOD_SHIFT, 0x53)));
        assert_eq!(parse("F13").unwrap().1, 0x7c);
        assert_eq!(parse("Alt+BracketLeft").unwrap().1, 0xdb);
        for bad in ["", "Alt", "Alt+", "F25", "A+B", "Alt+Foo"] {
            assert_eq!(parse(bad), None, "{bad}");
        }
    }
}
