//! The .rekey text format, and the recorder that writes it.

use std::collections::HashSet;
use std::str::FromStr;

/// Windows virtual-key code, plus `EXT` for extended keys. Mouse buttons have VK codes too.
pub type Key = u16;
pub const EXT: Key = 0x100;

/// How long `press` holds a key. Games that poll input miss zero-length presses.
const PRESS_MS: u32 = 20;

#[derive(Debug, PartialEq)]
pub enum Cmd {
    Move(i32, i32),
    Down(Key),
    Up(Key),
    /// Wheel delta, 120 per notch.
    Scroll(i32),
    Type(String),
    Wait(u32),
    /// `None` repeats until stopped.
    Repeat(Option<u32>, Vec<Cmd>),
}

#[rustfmt::skip]
const NAMES: &[(Key, &str)] = &[
    (0x01, "mouseleft"), (0x02, "mouseright"), (0x04, "mousemiddle"), (0x05, "mouse4"), (0x06, "mouse5"),
    (0xA2, "ctrl"), (0xA0, "shift"), (0xA4, "alt"), (0x15B, "win"),
    (0x1A3, "rctrl"), (0x1A1, "rshift"), (0x1A5, "ralt"), (0x15C, "rwin"), (0x15D, "menu"),
    (0x0D, "enter"), (0x1B, "esc"), (0x20, "space"), (0x09, "tab"), (0x08, "backspace"),
    (0x12E, "delete"), (0x12D, "insert"), (0x124, "home"), (0x123, "end"), (0x121, "pageup"), (0x122, "pagedown"),
    (0x125, "left"), (0x126, "up"), (0x127, "right"), (0x128, "down"),
    (0x14, "capslock"), (0x190, "numlock"), (0x91, "scrolllock"), (0x12C, "printscreen"), (0x13, "pause"),
    (0x6A, "numpadmultiply"), (0x6B, "numpadadd"), (0x6D, "numpadsubtract"), (0x6E, "numpaddecimal"),
    (0x16F, "numpaddivide"), (0x10D, "numpadenter"),
    // Named after the US layout.
    (0xBA, "semicolon"), (0xBB, "equals"), (0xBC, "comma"), (0xBD, "minus"), (0xBE, "period"), (0xBF, "slash"),
    (0xC0, "backtick"), (0xDB, "lbracket"), (0xDC, "backslash"), (0xDD, "rbracket"), (0xDE, "quote"), (0xE2, "intl"),
    (0x1AD, "volumemute"), (0x1AE, "volumedown"), (0x1AF, "volumeup"),
    (0x1B0, "medianext"), (0x1B1, "mediaprev"), (0x1B2, "mediastop"), (0x1B3, "mediaplay"),
];

fn key_name(key: Key) -> String {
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

fn parse_key(name: &str) -> Result<Key, String> {
    let name = name.to_lowercase();
    (1..0x200).find(|&k| key_name(k) == name).ok_or_else(|| format!("unknown key '{name}'"))
}

fn number<T: FromStr>(s: &str) -> Result<T, String> {
    s.parse().map_err(|_| format!("'{s}' is not a valid number"))
}

pub fn parse(text: &str) -> Result<Vec<Cmd>, String> {
    let mut cmds = Vec::new();
    // Enclosing blocks of the current `repeat`: its line, its count, the commands before it.
    let mut outer: Vec<(usize, Option<u32>, Vec<Cmd>)> = Vec::new();

    for (i, line) in text.lines().enumerate() {
        let mut parse_line = || -> Result<(), String> {
            let line = line.trim_start();
            let (name, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
            let args: Vec<&str> = rest.split('#').next().unwrap_or("").split_whitespace().collect();
            match (name.to_lowercase().as_str(), args.as_slice()) {
                ("", _) => {}
                (name, _) if name.starts_with('#') => {}
                ("move", [x, y]) => cmds.push(Cmd::Move(number(x)?, number(y)?)),
                ("down", [key]) => cmds.push(Cmd::Down(parse_key(key)?)),
                ("up", [key]) => cmds.push(Cmd::Up(parse_key(key)?)),
                ("press", [combo]) => {
                    let keys = combo.split('+').map(parse_key).collect::<Result<Vec<_>, _>>()?;
                    cmds.extend(keys.iter().map(|&k| Cmd::Down(k)));
                    cmds.push(Cmd::Wait(PRESS_MS));
                    cmds.extend(keys.iter().rev().map(|&k| Cmd::Up(k)));
                }
                ("type", _) => cmds.push(Cmd::Type(rest.to_string())),
                ("scroll", [n]) => cmds.push(Cmd::Scroll((number::<f64>(n)? * 120.0).round() as i32)),
                ("wait", [ms]) => cmds.push(Cmd::Wait(number(ms)?)),
                ("repeat", []) => outer.push((i + 1, None, std::mem::take(&mut cmds))),
                ("repeat", [n]) => outer.push((i + 1, Some(number(n)?), std::mem::take(&mut cmds))),
                ("end", []) => {
                    let (_, count, before) = outer.pop().ok_or("'end' without 'repeat'")?;
                    let body = std::mem::replace(&mut cmds, before);
                    cmds.push(Cmd::Repeat(count, body));
                }
                _ => return Err(format!("can't understand '{}'", line.trim_end())),
            }
            Ok(())
        };
        parse_line().map_err(|e| format!("Line {}: {e}", i + 1))?;
    }
    match outer.pop() {
        Some((line, ..)) => Err(format!("Line {line}: 'repeat' without 'end'")),
        None => Ok(cmds),
    }
}

/// Turns raw input events into script text. Times are milliseconds since any fixed point.
pub struct Recorder {
    move_interval: u64,
    out: String,
    now: Option<u64>,
    held: HashSet<Key>,
    last_move: Option<(u64, i32, i32)>,
    /// Newest move not written yet.
    pending: Option<(u64, i32, i32)>,
}

impl Recorder {
    pub fn new(moves_per_second: u64) -> Self {
        Recorder {
            move_interval: 1000 / moves_per_second.clamp(1, 1000),
            out: String::new(),
            now: None,
            held: HashSet::new(),
            last_move: None,
            pending: None,
        }
    }

    pub fn mouse_move(&mut self, t: u64, x: i32, y: i32) {
        // The mouse rested at the pending position, so that position matters.
        if self.pending.is_some_and(|p| t - p.0 >= self.move_interval) {
            self.flush_move();
        }
        self.pending = Some((t, x, y));
        if self.last_move.is_none_or(|l| t - l.0 >= self.move_interval) {
            self.flush_move();
        }
    }

    pub fn mouse_button(&mut self, t: u64, x: i32, y: i32, button: Key, down: bool) {
        self.move_to(t, x, y);
        self.key(t, button, down);
    }

    pub fn scroll(&mut self, t: u64, x: i32, y: i32, delta: i16) {
        self.move_to(t, x, y);
        self.push(t, &format!("scroll {}", f64::from(delta) / 120.0));
    }

    pub fn key(&mut self, t: u64, key: Key, down: bool) {
        let changed = if down { self.held.insert(key) } else { self.held.remove(&key) };
        let modifier = matches!(key & 0xFF, 0xA0..=0xA5 | 0x5B | 0x5C);
        // Keep auto-repeat (held backspace needs it), except for modifiers where it is only noise.
        // An "up" without a "down" is left over from before the recording started.
        if !changed && (!down || modifier) {
            return;
        }
        self.flush_move();
        self.push(t, &format!("{} {}", if down { "down" } else { "up" }, key_name(key)));
    }

    pub fn finish(mut self) -> String {
        self.flush_move();
        self.out
    }

    fn move_to(&mut self, t: u64, x: i32, y: i32) {
        self.flush_move();
        if self.last_move.is_none_or(|l| (l.1, l.2) != (x, y)) {
            self.pending = Some((t, x, y));
            self.flush_move();
        }
    }

    fn flush_move(&mut self) {
        if let Some((t, x, y)) = self.pending.take() {
            self.last_move = Some((t, x, y));
            self.push(t, &format!("move {x} {y}"));
        }
    }

    fn push(&mut self, t: u64, line: &str) {
        let wait = t - self.now.unwrap_or(t);
        if wait > 0 {
            self.out += &format!("wait {wait}\n");
        }
        self.now = Some(t);
        self.out += line;
        self.out.push('\n');
    }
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
    fn parses_a_handwritten_script() {
        let text = "# demo\r\n\r\n  MOVE -10 20 # comment\r\nrepeat 2\r\n  press ctrl+c\r\n  repeat\r\n    scroll -0.5\r\n  end\r\nend\r\ntype hi  #1 \r\n";
        assert_eq!(
            parse(text).unwrap(),
            [
                Cmd::Move(-10, 20),
                Cmd::Repeat(
                    Some(2),
                    vec![
                        Cmd::Down(0xA2),
                        Cmd::Down(0x43),
                        Cmd::Wait(PRESS_MS),
                        Cmd::Up(0x43),
                        Cmd::Up(0xA2),
                        Cmd::Repeat(None, vec![Cmd::Scroll(-60)]),
                    ]
                ),
                Cmd::Type("hi  #1 ".into()),
            ]
        );
    }

    #[test]
    fn errors_name_the_line() {
        for (text, error) in [
            ("wait 1\ndown foo", "Line 2: unknown key 'foo'"),
            ("wait -1", "Line 1: '-1' is not a valid number"),
            ("move 1", "Line 1: can't understand 'move 1'"),
            ("end", "Line 1: 'end' without 'repeat'"),
            ("\nrepeat 2\nwait 1", "Line 2: 'repeat' without 'end'"),
        ] {
            assert_eq!(parse(text), Err(error.to_string()));
        }
    }

    #[test]
    fn thins_moves_but_keeps_the_last_one_before_a_click() {
        let mut r = Recorder::new(10);
        r.mouse_move(0, 0, 0);
        r.mouse_move(10, 1, 1);
        r.mouse_move(20, 2, 2);
        r.mouse_button(50, 2, 2, 1, true);
        r.mouse_button(60, 3, 3, 1, false);
        let text = r.finish();
        assert_eq!(text, "move 0 0\nwait 20\nmove 2 2\nwait 30\ndown mouseleft\nwait 10\nmove 3 3\nup mouseleft\n");
        assert!(parse(&text).is_ok());
    }

    #[test]
    fn keeps_the_position_where_the_mouse_rested() {
        let mut r = Recorder::new(10);
        r.mouse_move(0, 0, 0);
        r.mouse_move(50, 5, 5);
        r.mouse_move(1000, 9, 9);
        assert_eq!(r.finish(), "move 0 0\nwait 50\nmove 5 5\nwait 950\nmove 9 9\n");
    }

    #[test]
    fn drops_stray_ups_and_modifier_repeat_only() {
        let mut r = Recorder::new(10);
        r.key(0, 0x0D, false);
        r.key(0, 0xA0, true);
        r.key(0, 0xA0, true);
        r.key(0, 0x41, true);
        r.key(0, 0x41, true);
        r.key(0, 0x41, false);
        assert_eq!(r.finish(), "down shift\ndown a\ndown a\nup a\n");
    }
}
