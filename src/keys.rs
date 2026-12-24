//! Keys: their codes and names, and the ones rekey keeps for itself.

use std::sync::OnceLock;

/// Windows virtual-key code, plus `EXT` for extended keys. Mouse buttons have VK codes too.
pub type Key = u16;
pub const EXT: Key = 0x100;

pub const SHIFT: Key = 0xA0;
pub const RSHIFT: Key = 0xA1 | EXT;
pub const CTRL: Key = 0xA2;
pub const RCTRL: Key = 0xA3 | EXT;
pub const ALT: Key = 0xA4;
pub const RALT: Key = 0xA5 | EXT;
pub const WIN: Key = 0x5B | EXT;
pub const RWIN: Key = 0x5C | EXT;

#[rustfmt::skip]
pub const NAMES: &[(Key, &str)] = &[
    (0x01, "mouseleft"), (0x02, "mouseright"), (0x04, "mousemiddle"), (0x05, "mouse4"), (0x06, "mouse5"),
    (CTRL, "ctrl"), (SHIFT, "shift"), (ALT, "alt"), (WIN, "win"),
    (RCTRL, "rctrl"), (RSHIFT, "rshift"), (RALT, "ralt"), (RWIN, "rwin"), (0x15D, "menu"),
    (0x0D, "enter"), (0x1B, "esc"), (0x20, "space"), (0x09, "tab"), (0x08, "backspace"),
    (0x12E, "delete"), (0x12D, "insert"), (0x124, "home"), (0x123, "end"), (0x121, "pageup"), (0x122, "pagedown"),
    (0x125, "left"), (0x126, "up"), (0x127, "right"), (0x128, "down"),
    (0x14, "capslock"), (0x190, "numlock"), (0x91, "scrolllock"), (0x12C, "printscreen"), (0x13, "pause"),
    (0x6A, "numpadmultiply"), (0x6B, "numpadadd"), (0x6D, "numpadsubtract"), (0x6E, "numpaddecimal"),
    (0x16F, "numpaddivide"), (0x10D, "numpadenter"),
    // Named after the US layout. Other layouts have these codes on other keys.
    (0xBA, "semicolon"), (0xBB, "equals"), (0xBC, "comma"), (0xBD, "minus"), (0xBE, "period"), (0xBF, "slash"),
    (0xC0, "backtick"), (0xDB, "lbracket"), (0xDC, "backslash"), (0xDD, "rbracket"), (0xDE, "quote"), (0xE2, "intl"),
    (0x1AD, "volumemute"), (0x1AE, "volumedown"), (0x1AF, "volumeup"),
    (0x1B0, "medianext"), (0x1B1, "mediaprev"), (0x1B2, "mediastop"), (0x1B3, "mediaplay"),
];

pub fn is_modifier(key: Key) -> bool {
    // Some programs send them with or without EXT, whichever is right.
    matches!(key & 0xFF, 0xA0..=0xA5 | 0x5B | 0x5C)
}

pub fn is_mouse(key: Key) -> bool {
    (1..=6).contains(&key) && key != 3
}

/// The digits and operators of the number pad. Its Enter is not one of them.
pub fn is_numpad(key: Key) -> bool {
    matches!(key & 0xFF, 0x60..=0x6F)
}

pub fn key_name(key: Key) -> String {
    match key {
        0x30..=0x39 | 0x41..=0x5A => (key as u8 as char).to_ascii_lowercase().to_string(),
        0x60..=0x69 => format!("numpad{}", key - 0x60),
        0x70..=0x87 => format!("f{}", key - 0x6F),
        _ => match NAMES.iter().find(|n| n.0 == key) {
            Some(n) => n.1.to_string(),
            None => format!("0x{key:02x}"),
        },
    }
}

pub fn parse_key(name: &str) -> Result<Key, String> {
    let name = name.to_lowercase();
    (1..0x200).find(|&k| key_name(k) == name).ok_or_else(|| format!("unknown key '{name}'"))
}

pub fn parse_combo(s: &str) -> Result<Vec<Key>, String> {
    s.split('+').map(parse_key).collect()
}

/// The global hotkeys of rekey itself. The stop key also starts playing.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ControlKeys {
    pub record: Key,
    pub stop: Key,
}

impl Default for ControlKeys {
    fn default() -> Self {
        ControlKeys { record: 0x78, stop: 0x79 }
    }
}

impl ControlKeys {
    fn check_trigger(self, key: Key) -> Result<(), String> {
        if key == self.record || key == self.stop {
            return Err(format!("{} controls rekey, so scripts can't take it over", key_name(key)));
        }
        Ok(())
    }

    /// The stop key also stops a script that presses it itself. The record key does nothing while one plays.
    fn check_send(self, key: Key) -> Result<(), String> {
        if key == self.stop {
            let other = if key_name(key) == "f8" { "f7" } else { "f8" };
            return Err(format!(
                "{} stops scripts, so they can't press it. --stop-key {other} chooses another key",
                key_name(key)
            ));
        }
        Ok(())
    }
}

/// Set once at the start, before anything is parsed.
pub static CONTROL_KEYS: OnceLock<ControlKeys> = OnceLock::new();

pub fn control_keys() -> ControlKeys {
    CONTROL_KEYS.get().copied().unwrap_or_default()
}

pub fn check_trigger(key: Key) -> Result<(), String> {
    control_keys().check_trigger(key)
}

pub fn check_send(key: Key) -> Result<(), String> {
    control_keys().check_send(key)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_key_name_parses_back_to_its_key() {
        for key in 1..0x200 {
            assert_eq!(parse_key(&key_name(key)), Ok(key));
        }
    }

    #[test]
    fn numpad_digits_have_readable_names() {
        assert_eq!((key_name(0x60), key_name(0x69)), ("numpad0".into(), "numpad9".into()));
    }

    #[test]
    fn chosen_control_keys_replace_the_defaults() {
        // The keys can be set only once per process, so this test runs itself again in a new one.
        const CHILD: &str = "REKEY_TEST_CONTROL_KEYS";
        if std::env::var_os(CHILD).is_some() {
            CONTROL_KEYS.set(ControlKeys { record: 0x76, stop: 0x77 }).unwrap();
            assert!(check_trigger(0x77).is_err() && check_send(0x77).is_err());
            assert!(check_trigger(0x79).is_ok() && check_send(0x79).is_ok());
            return;
        }
        let name = "keys::tests::chosen_control_keys_replace_the_defaults";
        let mut child = std::process::Command::new(std::env::current_exe().unwrap());
        let output = child.args(["--exact", name]).env(CHILD, "1").output().unwrap();
        let text = String::from_utf8_lossy(&output.stdout);
        assert!(output.status.success() && text.contains("1 passed"), "{text}");
    }

    #[test]
    fn only_the_chosen_control_keys_are_off_limits() {
        let keys = ControlKeys { record: 0x76, stop: 0x77 };
        assert_eq!(keys.check_trigger(0x77), Err("f8 controls rekey, so scripts can't take it over".into()));
        assert!(keys.check_trigger(0x76).is_err());
        assert!(keys.check_trigger(0x78).is_ok() && keys.check_trigger(0x79).is_ok());
        // Pressing the record key is harmless.
        assert!(keys.check_send(0x77).is_err() && keys.check_send(0x76).is_ok());
    }

    #[test]
    fn only_buttons_count_as_mouse() {
        let buttons: Vec<Key> = (1..0x200).filter(|&key| is_mouse(key)).collect();
        assert_eq!(buttons, [1, 2, 4, 5, 6]);
    }
}
