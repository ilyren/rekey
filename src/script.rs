//! The .rekey text format.

use crate::expr::{Expr, Value, is_name};
use std::mem::{replace, take};

/// Windows virtual-key code, plus `EXT` for extended keys. Mouse buttons have VK codes too.
pub type Key = u16;
pub const EXT: Key = 0x100;

#[derive(Debug, PartialEq)]
pub enum Cmd {
    Set(String, Expr),
    /// x, y, and the milliseconds to glide there.
    Move(Expr, Expr, Option<Expr>),
    /// The same, relative to where the mouse is.
    MoveBy(Expr, Expr, Option<Expr>),
    Down(Key),
    Up(Key),
    Press(Vec<Key>),
    /// Wheel notches. Positive is up.
    Scroll(Expr),
    /// Wheel notches sideways. Positive is right.
    HScroll(Expr),
    Type(Expr),
    /// Milliseconds.
    Wait(Expr),
    /// `None` repeats until stopped.
    Repeat(Option<Expr>, Block),
    While(Expr, Block),
    /// Variable, range, body.
    For(String, Expr, Block),
    /// Runs the first block whose condition holds.
    If(Vec<(Expr, Block)>),
    /// Leaves the innermost loop.
    Break,
}

/// Command names, which can't be variables.
const COMMANDS: &[&str] = &[
    "move", "moveby", "down", "up", "press", "type", "scroll", "hscroll", "wait", "repeat", "while", "for", "if",
    "else", "end", "on", "remap", "break",
];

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

pub fn is_modifier(key: Key) -> bool {
    matches!(key & 0xFF, 0xA0..=0xA5 | 0x5B | 0x5C)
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

fn parse_key(name: &str) -> Result<Key, String> {
    let name = name.to_lowercase();
    (1..0x200).find(|&k| key_name(k) == name).ok_or_else(|| format!("unknown key '{name}'"))
}

/// Commands in order, each with the line it came from.
pub type Block = Vec<(usize, Cmd)>;

pub struct Hotkey {
    /// The keys to hold, then the one that sets it off.
    pub keys: Vec<Key>,
    pub body: Block,
}

#[derive(Default)]
pub struct Script {
    /// Runs once, at the start.
    pub main: Block,
    pub hotkeys: Vec<Hotkey>,
    /// From, to.
    pub remaps: Vec<(Key, Key)>,
}

/// Reads a script line by line.
#[derive(Default)]
pub struct Parser {
    pub line: usize,
    cmds: Block,
    hotkeys: Vec<Hotkey>,
    remaps: Vec<(Key, Key)>,
    /// Blocks we are inside of. Each keeps the commands that came before it until its `end`.
    outer: Vec<Open>,
}

struct Open {
    line: usize,
    kind: Kind,
    before: Block,
}

enum Kind {
    On(Vec<Key>),
    Repeat(Option<Expr>),
    While(Expr),
    For(String, Expr),
    If {
        done: Vec<(Expr, Block)>,
        /// `None` once inside the final `else`.
        condition: Option<Expr>,
    },
}

impl Parser {
    pub fn feed(&mut self, line: &str) -> Result<(), String> {
        self.line += 1;
        let line = line.trim_start();
        if line.is_empty() || line.starts_with('#') {
            return Ok(());
        }
        if let Some((name, value)) = line.split_once('=')
            && is_name(name.trim_end())
            && !COMMANDS.contains(&name.trim_end())
            && !value.starts_with('=')
        {
            return self.push(Cmd::Set(name.trim_end().into(), Expr::parse(uncomment(value))?));
        }

        let (name, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
        let code = uncomment(rest).trim();
        let name = name.to_lowercase();
        match (name.as_str(), split_args(code).as_slice()) {
            ("move" | "moveby", [x, y, ms @ ..]) if ms.len() < 2 => {
                let (x, y) = (Expr::parse(x)?, Expr::parse(y)?);
                let ms = ms.first().map(|ms| Expr::parse(ms)).transpose()?;
                self.push(if name == "move" { Cmd::Move(x, y, ms) } else { Cmd::MoveBy(x, y, ms) })
            }
            ("move" | "moveby", _) => Err(format!("{name} needs x and y. Put math in parentheses: {name} (x + 10) y")),
            ("down", [key]) => self.push(Cmd::Down(parse_key(key)?)),
            ("up", [key]) => self.push(Cmd::Up(parse_key(key)?)),
            ("press", [combo]) => self.push(Cmd::Press(parse_combo(combo)?)),
            ("on" | "remap", _) if !self.outer.is_empty() => {
                Err(format!("'{name}' can't be inside another block. Is an 'end' missing?"))
            }
            ("on", [combo]) => {
                let keys = parse_combo(combo)?;
                check_trigger(keys[keys.len() - 1])?;
                self.open(Kind::On(keys))
            }
            ("remap", [from, to]) => {
                let from = parse_key(from)?;
                check_trigger(from)?;
                self.remaps.push((from, parse_key(to)?));
                Ok(())
            }
            ("type", _) => self.push(Cmd::Type(Expr::parse_template(rest)?)),
            ("scroll", _) => self.push(Cmd::Scroll(Expr::parse(code)?)),
            ("hscroll", _) => self.push(Cmd::HScroll(Expr::parse(code)?)),
            ("wait", _) => self.push(Cmd::Wait(Expr::parse(code)?)),
            ("repeat", []) => self.open(Kind::Repeat(None)),
            ("repeat", _) => self.open(Kind::Repeat(Some(Expr::parse(code)?))),
            ("while", _) => self.open(Kind::While(Expr::parse(code)?)),
            ("for", [name, "in", ..]) if is_name(name) && !COMMANDS.contains(name) => {
                let range = Expr::parse(code.split_once(" in ").map_or("", |(_, range)| range))?;
                if !range.is_range() {
                    return Err("'for' needs a range: for i in 1..10".into());
                }
                self.open(Kind::For(name.to_string(), range))
            }
            ("for", _) => Err("'for' looks like this: for i in 1..10".into()),
            ("if", _) => self.open(Kind::If { done: vec![], condition: Some(Expr::parse(code)?) }),
            ("else", []) => self.next_branch(None),
            ("else", ["if", ..]) => self.next_branch(Some(Expr::parse(&code["if".len()..])?)),
            ("break", []) => {
                let is_loop = |o: &Open| matches!(o.kind, Kind::Repeat(_) | Kind::While(_) | Kind::For(..));
                if !self.outer.iter().any(is_loop) {
                    return Err("'break' only works inside repeat, while and for".into());
                }
                self.push(Cmd::Break)
            }
            ("end", []) => self.close(),
            _ => Err(format!("can't understand '{}'", line.trim_end())),
        }
    }

    /// The commands so far, unless a block is still open. For running input as it comes in.
    pub fn take_ready(&mut self) -> Result<Option<Block>, String> {
        if !self.hotkeys.is_empty() || !self.remaps.is_empty() {
            return Err("'on' and 'remap' only work in the script itself".into());
        }
        let ready = self.outer.is_empty() && !self.cmds.is_empty();
        Ok(ready.then(|| take(&mut self.cmds)))
    }

    /// Fails if a block is still open.
    pub fn finish(mut self) -> Result<Script, String> {
        match self.outer.pop() {
            Some(open) => Err(format!("Line {}: this block has no 'end'", open.line)),
            None => Ok(Script { main: self.cmds, hotkeys: self.hotkeys, remaps: self.remaps }),
        }
    }

    fn push(&mut self, cmd: Cmd) -> Result<(), String> {
        self.cmds.push((self.line, cmd));
        Ok(())
    }

    fn open(&mut self, kind: Kind) -> Result<(), String> {
        self.outer.push(Open { line: self.line, kind, before: take(&mut self.cmds) });
        Ok(())
    }

    fn next_branch(&mut self, next: Option<Expr>) -> Result<(), String> {
        match self.outer.last_mut() {
            Some(Open { kind: Kind::If { done, condition }, .. }) if condition.is_some() => {
                done.extend(condition.take().map(|c| (c, take(&mut self.cmds))));
                *condition = next;
                Ok(())
            }
            _ => Err("'else' without 'if'".into()),
        }
    }

    fn close(&mut self) -> Result<(), String> {
        let open = self.outer.pop().ok_or("'end' without a block to end")?;
        let body = replace(&mut self.cmds, open.before);
        let cmd = match open.kind {
            Kind::On(keys) => {
                self.hotkeys.push(Hotkey { keys, body });
                return Ok(());
            }
            Kind::Repeat(count) => Cmd::Repeat(count, body),
            Kind::While(condition) => Cmd::While(condition, body),
            Kind::For(name, range) => Cmd::For(name, range, body),
            Kind::If { mut done, condition } => {
                done.push((condition.unwrap_or(Expr::Value(Value::Num(1.0))), body));
                Cmd::If(done)
            }
        };
        self.cmds.push((open.line, cmd));
        Ok(())
    }
}

fn parse_combo(s: &str) -> Result<Vec<Key>, String> {
    s.split('+').map(parse_key).collect()
}

fn check_trigger(key: Key) -> Result<(), String> {
    match key_name(key).as_str() {
        name @ ("f9" | "f10") => Err(format!("{name} controls rekey, so scripts can't take it over")),
        _ => Ok(()),
    }
}

/// Cuts off a trailing comment.
fn uncomment(s: &str) -> &str {
    let mut quoted = false;
    let end = s.find(|c| {
        quoted ^= c == '"';
        c == '#' && !quoted
    });
    &s[..end.unwrap_or(s.len())]
}

/// Splits at spaces, except inside quotes and parentheses.
fn split_args(s: &str) -> Vec<&str> {
    let (mut quoted, mut depth) = (false, 0);
    let split = s.split(|c: char| {
        match c {
            '"' => quoted = !quoted,
            '(' if !quoted => depth += 1,
            ')' if !quoted => depth -= 1,
            _ => {}
        }
        c.is_whitespace() && !quoted && depth == 0
    });
    split.filter(|arg| !arg.is_empty()).collect()
}

pub fn parse(text: &str) -> Result<Script, String> {
    let mut parser = Parser::default();
    for line in text.lines() {
        parser.feed(line).map_err(|e| format!("Line {}: {e}", parser.line))?;
    }
    parser.finish()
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
    fn errors_name_the_line() {
        for (text, error) in [
            ("wait 1\ndown foo", "Line 2: unknown key 'foo'"),
            ("wait 1 +", "Line 1: expected a value"),
            ("move 1", "Line 1: move needs x and y. Put math in parentheses: move (x + 10) y"),
            ("jump", "Line 1: can't understand 'jump'"),
            ("wait = 5", "Line 1: unexpected '='"),
            ("if 1\nbreak\nend", "Line 2: 'break' only works inside repeat, while and for"),
            ("end", "Line 1: 'end' without a block to end"),
            ("else", "Line 1: 'else' without 'if'"),
            ("if 1\nelse\nelse\nend", "Line 3: 'else' without 'if'"),
            ("for i in 5\nend", "Line 1: 'for' needs a range: for i in 1..10"),
            ("if 1\nrepeat\nend", "Line 1: this block has no 'end'"),
            ("on ctrl+f10\nend", "Line 1: f10 controls rekey, so scripts can't take it over"),
            ("on x\non y\nend", "Line 2: 'on' can't be inside another block. Is an 'end' missing?"),
            ("\nrepeat 2\nwait 1", "Line 2: this block has no 'end'"),
        ] {
            assert_eq!(parse(text).err().as_deref(), Some(error));
        }
    }
}
