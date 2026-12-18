//! Keyboard shortcut parsing and formatting ("Ctrl+Shift+K").
//!
//! Virtual-key codes follow the Win32 `VK_*` numbering.

/// A global shortcut.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Hotkey {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub win: bool,
    /// Win32 virtual-key code.
    pub vk: u16,
}

const NAMED: &[(&str, u16)] = &[
    ("Space", 0x20),
    ("Enter", 0x0D),
    ("Tab", 0x09),
    ("Backspace", 0x08),
    ("Esc", 0x1B),
    ("Insert", 0x2D),
    ("Delete", 0x2E),
    ("Home", 0x24),
    ("End", 0x23),
    ("PageUp", 0x21),
    ("PageDown", 0x22),
    ("Up", 0x26),
    ("Down", 0x28),
    ("Left", 0x25),
    ("Right", 0x27),
    ("Pause", 0x13),
    ("`", 0xC0),
    ("-", 0xBD),
    ("=", 0xBB),
    ("[", 0xDB),
    ("]", 0xDD),
    ("\\", 0xDC),
    (";", 0xBA),
    ("'", 0xDE),
    (",", 0xBC),
    (".", 0xBE),
    ("/", 0xBF),
    ("Num0", 0x60),
    ("Num1", 0x61),
    ("Num2", 0x62),
    ("Num3", 0x63),
    ("Num4", 0x64),
    ("Num5", 0x65),
    ("Num6", 0x66),
    ("Num7", 0x67),
    ("Num8", 0x68),
    ("Num9", 0x69),
];

const ALIASES: &[(&str, u16)] = &[
    ("spacebar", 0x20),
    ("return", 0x0D),
    ("escape", 0x1B),
    ("ins", 0x2D),
    ("del", 0x2E),
    ("pgup", 0x21),
    ("pgdn", 0x22),
    ("backquote", 0xC0),
    ("grave", 0xC0),
    ("tilde", 0xC0),
];

fn key_name(vk: u16) -> Option<String> {
    match vk {
        0x30..=0x39 | 0x41..=0x5A => Some((vk as u8 as char).to_string()),
        0x70..=0x87 => Some(format!("F{}", vk - 0x6F)),
        _ => NAMED.iter().find(|(_, v)| *v == vk).map(|(n, _)| (*n).to_string()),
    }
}

fn parse_key(s: &str) -> Option<u16> {
    let l = s.to_ascii_lowercase();
    if s.len() == 1 {
        let c = s.as_bytes()[0].to_ascii_uppercase();
        if c.is_ascii_alphanumeric() {
            return Some(c as u16);
        }
    }
    if let Some(n) = l.strip_prefix('f')
        && let Ok(n) = n.parse::<u16>()
        && (1..=24).contains(&n)
    {
        return Some(0x6F + n);
    }
    NAMED.iter().find(|(n, _)| n.eq_ignore_ascii_case(s)).or_else(|| ALIASES.iter().find(|(n, _)| *n == l)).map(|(_, v)| *v)
}

impl Hotkey {
    /// Parses "Ctrl+Alt+K", "Alt+Space", "Win+Shift+F". Requires at least
    /// one modifier unless the key is a function key.
    pub fn parse(s: &str) -> Option<Hotkey> {
        let mut h = Hotkey { ctrl: false, alt: false, shift: false, win: false, vk: 0 };
        let parts: Vec<&str> = s.split('+').map(str::trim).collect();
        // Allow "Ctrl++" style for the plus key: not supported, keep simple.
        let (key, mods) = parts.split_last()?;
        for m in mods {
            match m.to_ascii_lowercase().as_str() {
                "ctrl" | "control" => h.ctrl = true,
                "alt" => h.alt = true,
                "shift" => h.shift = true,
                "win" | "windows" | "super" | "meta" => h.win = true,
                _ => return None,
            }
        }
        h.vk = parse_key(key)?;
        let is_fkey = (0x70..=0x87).contains(&h.vk);
        if !(h.ctrl || h.alt || h.win || is_fkey) {
            return None;
        }
        Some(h)
    }

    /// Win32 `MOD_*` flags (without `MOD_NOREPEAT`).
    pub fn modifiers(&self) -> u32 {
        (self.alt as u32) | (self.ctrl as u32) << 1 | (self.shift as u32) << 2 | (self.win as u32) << 3
    }
}

impl std::fmt::Display for Hotkey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut parts = Vec::new();
        if self.ctrl {
            parts.push("Ctrl".to_string());
        }
        if self.alt {
            parts.push("Alt".to_string());
        }
        if self.shift {
            parts.push("Shift".to_string());
        }
        if self.win {
            parts.push("Win".to_string());
        }
        parts.push(key_name(self.vk).unwrap_or_else(|| format!("0x{:02X}", self.vk)));
        f.write_str(&parts.join("+"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        for s in ["Alt+Space", "Ctrl+Shift+K", "Alt+Win+F2", "Ctrl+`", "F8", "Ctrl+Alt+Num5"] {
            let h = Hotkey::parse(s).unwrap();
            assert_eq!(h.to_string(), s);
        }
    }

    #[test]
    fn flexible_input() {
        assert_eq!(Hotkey::parse("alt + space"), Hotkey::parse("Alt+Space"));
        assert_eq!(Hotkey::parse("control+escape").unwrap().vk, 0x1B);
        assert_eq!(Hotkey::parse("Alt+Space").unwrap().modifiers(), 1);
        assert_eq!(Hotkey::parse("Ctrl+Shift+Win+A").unwrap().modifiers(), 2 | 4 | 8);
    }

    #[test]
    fn rejects() {
        for s in ["", "Space", "K", "Ctrl+", "Hyper+K", "Ctrl+F25", "Ctrl+Banana"] {
            assert!(Hotkey::parse(s).is_none(), "{s}");
        }
    }
}
