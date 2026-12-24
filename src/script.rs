//! The .rekey text format.

use crate::expr::{Expr, Value, is_name};
use std::cell::RefCell;
use std::collections::HashMap;
use std::mem::{replace, take};
use std::sync::OnceLock;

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
    /// Keys, and how long to hold them if not as long as usual.
    Press(Vec<Key>, Option<Expr>),
    /// Key names that contain values.
    PressNamed(Expr, Option<Expr>),
    /// Wheel notches. Positive is up.
    Scroll(Expr),
    /// Wheel notches sideways. Positive is right.
    HScroll(Expr),
    /// Text, and the hold and gap per key if not the usual ones.
    Type(Expr, Option<Expr>, Option<Expr>),
    /// Changes the usual hold and gap.
    Timing(Expr, Expr),
    /// The same as plain characters, all at once.
    Paste(Expr),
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
    /// Leaves the function with this value.
    Return(Expr),
    /// Calls a function and ignores its result.
    Call(Expr),
}

/// Command names, which can't be variables.
const COMMANDS: &[&str] = &[
    "move", "moveby", "down", "up", "press", "type", "scroll", "hscroll", "wait", "repeat", "while", "for", "if",
    "else", "end", "on", "remap", "break", "function", "return", "paste", "timing",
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
    // Named after the US layout. Other layouts have these codes on other keys.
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

pub fn parse_key(name: &str) -> Result<Key, String> {
    let name = name.to_lowercase();
    (1..0x200).find(|&k| key_name(k) == name).ok_or_else(|| format!("unknown key '{name}'"))
}

/// Commands in order, each with the line it came from.
pub type Block = Vec<(usize, Cmd)>;

pub struct Hotkey {
    line: usize,
    /// The keys to hold, then the one that sets it off.
    pub keys: Vec<Key>,
    /// Written with a *: runs whatever other modifiers are held.
    pub any_modifiers: bool,
    pub body: Block,
}

pub struct Function {
    pub params: Vec<String>,
    pub body: Block,
}

#[derive(Default)]
pub struct Script {
    /// Runs once, at the start.
    pub main: Block,
    pub hotkeys: Vec<Hotkey>,
    /// From, to.
    pub remaps: Vec<(Key, Key)>,
    pub functions: HashMap<String, Function>,
    /// Keys that `held` asks for.
    pub held_keys: Vec<Key>,
}

impl Script {
    /// The function with this name, if it takes this many values.
    pub fn function(&self, name: &str, given: usize) -> Result<&Function, String> {
        let function = self.functions.get(name).ok_or_else(|| format!("unknown function '{name}'"))?;
        match function.params.len() {
            wanted if wanted != given => Err(format!("'{name}' takes {wanted} value(s), but got {given}")),
            _ => Ok(function),
        }
    }
}

/// Reads a script line by line.
#[derive(Default)]
pub struct Parser {
    pub line: usize,
    cmds: Block,
    hotkeys: Vec<Hotkey>,
    remaps: Vec<(Key, Key)>,
    functions: HashMap<String, Function>,
    held_keys: RefCell<Vec<Key>>,
    /// Line, function and number of values of every call.
    calls: RefCell<Vec<(usize, String, usize)>>,
    /// Blocks we are inside of. Each keeps the commands that came before it until its `end`.
    outer: Vec<Open>,
}

struct Open {
    line: usize,
    kind: Kind,
    before: Block,
}

enum Kind {
    /// Keys, and whether other modifiers may be held.
    On(Vec<Key>, bool),
    /// Name and parameters.
    Function(String, Vec<String>),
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
            return self.push(Cmd::Set(name.trim_end().into(), self.expr(uncomment(value))?));
        }
        if let Some((name, _)) = line.split_once('(')
            && can_name_function(name.trim_end())
        {
            return match self.expr(uncomment(line))? {
                call @ Expr::Call(..) => self.push(Cmd::Call(call)),
                _ => Err(format!("can't understand '{}'", line.trim_end())),
            };
        }

        let (name, timing, rest) = split_timing(line)?;
        let mut timing =
            split_args(timing).into_iter().map(|ms| self.expr(ms)).collect::<Result<Vec<_>, _>>()?.into_iter();
        let (hold, gap) = (timing.next(), timing.next());
        let code = uncomment(rest).trim();
        let name = name.to_lowercase();
        match (name.as_str(), split_args(code).as_slice()) {
            ("move" | "moveby", [x, y, ms @ ..]) if ms.len() < 2 => {
                let (x, y) = (self.expr(x)?, self.expr(y)?);
                let ms = ms.first().map(|ms| self.expr(ms)).transpose()?;
                self.push(if name == "move" { Cmd::Move(x, y, ms) } else { Cmd::MoveBy(x, y, ms) })
            }
            ("move" | "moveby", _) => Err(format!("{name} needs x and y. Put math in parentheses: {name} (x + 10) y")),
            ("down", [key]) => self.push(Cmd::Down(parse_key(key)?)),
            ("up", [key]) => self.push(Cmd::Up(parse_key(key)?)),
            ("type" | "press", _) if timing.next().is_some() || name == "press" && gap.is_some() => {
                Err("write type(hold gap) or press(hold), in milliseconds: type(10 5) hello".into())
            }
            ("press", _) if code.contains('{') => {
                self.push(Cmd::PressNamed(self.watch(Expr::parse_template(code)?), hold))
            }
            ("press", [combo]) => self.push(Cmd::Press(parse_combo(combo)?, hold)),
            ("on" | "remap" | "function", _) if !self.outer.is_empty() => {
                Err(format!("'{name}' can't be inside another block. Is an 'end' missing?"))
            }
            ("on", [combo]) => {
                let any_modifiers = combo.starts_with('*');
                let keys = parse_combo(combo.trim_start_matches('*'))?;
                check_trigger(keys[keys.len() - 1])?;
                // The order of the keys held before the last one doesn't matter.
                let same = |a: &[Key], b: &[Key]| a.last() == b.last() && a.iter().all(|key| b.contains(key));
                if self
                    .hotkeys
                    .iter()
                    .any(|h| h.any_modifiers == any_modifiers && same(&h.keys, &keys) && same(&keys, &h.keys))
                {
                    return Err(format!("there already is a hotkey '{combo}'"));
                }
                self.open(Kind::On(keys, any_modifiers))
            }
            ("remap", [from, to]) => {
                let from = parse_key(from)?;
                check_trigger(from)?;
                if self.remaps.iter().any(|remap| remap.0 == from) {
                    return Err(format!("'{}' is already remapped", key_name(from)));
                }
                self.remaps.push((from, parse_key(to)?));
                Ok(())
            }
            ("function", _) => {
                let (name, params) = parse_function(code).ok_or("'function' looks like this: function add(a, b)")?;
                if self.functions.contains_key(&name) {
                    return Err(format!("there already is a function '{name}'"));
                }
                self.open(Kind::Function(name, params))
            }
            ("return", _) => {
                if !matches!(self.outer.first(), Some(Open { kind: Kind::Function(..), .. })) {
                    return Err("'return' only works inside a function".into());
                }
                self.push(Cmd::Return(self.expr(if code.is_empty() { "0" } else { code })?))
            }
            ("type", _) => self.push(Cmd::Type(self.watch(Expr::parse_template(rest)?), hold, gap)),
            ("timing", [hold, gap]) => self.push(Cmd::Timing(self.expr(hold)?, self.expr(gap)?)),
            ("timing", _) => Err("timing needs a hold and a gap in milliseconds: timing 20 20".into()),
            ("paste", _) => self.push(Cmd::Paste(self.watch(Expr::parse_template(rest)?))),
            ("scroll", _) => self.push(Cmd::Scroll(self.expr(code)?)),
            ("hscroll", _) => self.push(Cmd::HScroll(self.expr(code)?)),
            ("wait", _) => self.push(Cmd::Wait(self.expr(code)?)),
            ("repeat", []) => self.open(Kind::Repeat(None)),
            ("repeat", _) => self.open(Kind::Repeat(Some(self.expr(code)?))),
            ("while", _) => self.open(Kind::While(self.expr(code)?)),
            ("for", [name, "in", ..]) if is_name(name) && !COMMANDS.contains(name) => {
                let range = self.expr(code.split_once(" in ").map_or("", |(_, range)| range))?;
                if !range.is_range() {
                    return Err("'for' needs a range: for i in 1..10".into());
                }
                self.open(Kind::For(name.to_string(), range))
            }
            ("for", _) => Err("'for' looks like this: for i in 1..10".into()),
            ("if", _) => self.open(Kind::If { done: vec![], condition: Some(self.expr(code)?) }),
            ("else", []) => self.next_branch(None),
            ("else", ["if", ..]) => self.next_branch(Some(self.expr(&code["if".len()..])?)),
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

    fn expr(&self, s: &str) -> Result<Expr, String> {
        Ok(self.watch(Expr::parse(s)?))
    }

    fn watch(&self, expr: Expr) -> Expr {
        expr.visit(&mut |e| match e {
            Expr::Held(key) => self.held_keys.borrow_mut().push(*key),
            Expr::Call(name, args) => self.calls.borrow_mut().push((self.line, name.clone(), args.len())),
            _ => {}
        });
        expr
    }

    /// The commands so far, unless a block is still open. For running input as it comes in.
    pub fn take_ready(&mut self) -> Result<Option<Block>, String> {
        if !self.hotkeys.is_empty() || !self.remaps.is_empty() || !self.functions.is_empty() {
            return Err("'on', 'remap' and 'function' only work in the script itself".into());
        }
        if !self.held_keys.borrow().is_empty() {
            return Err("'held' only works in the script itself. Input can call a function that uses it".into());
        }
        let ready = self.outer.is_empty() && !self.cmds.is_empty();
        Ok(ready.then(|| take(&mut self.cmds)))
    }

    /// Fails if a block is still open.
    pub fn finish(mut self) -> Result<Script, String> {
        match self.outer.pop() {
            Some(open) => Err(format!("Line {}: this block has no 'end'", open.line)),
            None => Ok(Script {
                main: self.cmds,
                hotkeys: self.hotkeys,
                remaps: self.remaps,
                functions: self.functions,
                held_keys: self.held_keys.into_inner(),
            }),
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
            Kind::On(keys, any_modifiers) => {
                self.hotkeys.push(Hotkey { line: open.line, keys, any_modifiers, body });
                return Ok(());
            }
            Kind::Function(name, params) => {
                self.functions.insert(name, Function { params, body });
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

fn can_name_function(s: &str) -> bool {
    s != "held" && is_name(s) && !COMMANDS.contains(&s.to_lowercase().as_str())
}

/// The name and parameters in `add(a, b)`.
fn parse_function(s: &str) -> Option<(String, Vec<String>)> {
    let (name, params) = s.strip_suffix(')')?.split_once('(')?;
    let mut params: Vec<&str> = params.split(',').map(str::trim).collect();
    if params == [""] {
        params.clear();
    }
    let valid = can_name_function(name.trim_end()) && params.iter().all(|p| is_name(p) && !COMMANDS.contains(p));
    valid.then(|| (name.trim_end().into(), params.into_iter().map(String::from).collect()))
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
}

/// Set once at the start, before anything is parsed.
pub static CONTROL_KEYS: OnceLock<ControlKeys> = OnceLock::new();

pub fn control_keys() -> ControlKeys {
    CONTROL_KEYS.get().copied().unwrap_or_default()
}

pub fn check_trigger(key: Key) -> Result<(), String> {
    control_keys().check_trigger(key)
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

/// Splits `type(10 5) hello` into the command, what is in the parentheses, and the rest.
fn split_timing(line: &str) -> Result<(&str, &str, &str), String> {
    if let Some((name, inner)) = line.split_once('(')
        && ["type", "press"].contains(&name.to_lowercase().as_str())
    {
        let mut depth = 1;
        let end = inner.find(|c| {
            depth += i32::from(c == '(') - i32::from(c == ')');
            depth == 0
        });
        let end = end.ok_or("missing ')'")?;
        let rest = &inner[end + 1..];
        return Ok((name, &inner[..end], rest.strip_prefix(char::is_whitespace).unwrap_or(rest)));
    }
    let (name, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
    Ok((name, "", rest))
}

/// Splits at spaces and commas, except inside quotes and parentheses.
fn split_args(s: &str) -> Vec<&str> {
    let (mut quoted, mut depth) = (false, 0);
    let split = s.split(|c: char| {
        match c {
            '"' => quoted = !quoted,
            '(' if !quoted => depth += 1,
            ')' if !quoted => depth -= 1,
            _ => {}
        }
        (c.is_whitespace() || c == ',') && !quoted && depth == 0
    });
    split.filter(|arg| !arg.is_empty()).collect()
}

pub fn parse(text: &str) -> Result<Script, String> {
    let mut parser = Parser::default();
    for line in text.lines() {
        parser.feed(line).map_err(|e| format!("Line {}: {e}", parser.line))?;
    }
    let calls = parser.calls.take();
    let script = parser.finish()?;
    for (line, name, given) in calls {
        script.function(&name, given).map_err(|e| format!("Line {line}: {e}"))?;
    }
    for Hotkey { line, keys, .. } in &script.hotkeys {
        let remapped = |key: &Key| script.remaps.iter().any(|(from, _)| from == key);
        // Another key can stand in for a remapped modifier, but only a real press of the last key counts.
        let replaced = |key: &Key| Some(key) != keys.last() && script.remaps.iter().any(|(_, to)| to == key);
        if let Some(&key) = keys.iter().find(|key| remapped(key) && !replaced(key)) {
            return Err(format!("Line {line}: this hotkey never runs, because '{}' is remapped", key_name(key)));
        }
    }
    Ok(script)
}

/// The line that an error from `parse` or `Player::play` is about.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn error_line(error: &str) -> Option<usize> {
    error.strip_prefix("Line ")?.split_once(':')?.0.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn everything_is_documented() {
        let docs = include_str!("../DOCS.md");
        for name in COMMANDS.iter().chain(NAMES.iter().map(|(_, name)| name)) {
            assert!(docs.contains(&format!("`{name}`")) || docs.contains(&format!("`{name} ")), "{name}");
        }
    }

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
    fn quotes_protect_parentheses_and_spaces() {
        for text in ["(", ")", "a b", "a, b"] {
            let script = parse(&format!("move f(\"{text}\") 2\nfunction f(a)\nend")).unwrap();
            assert!(matches!(&script.main[0].1, Cmd::Move(_, y, None) if *y == Expr::Value(Value::Num(2.0))), "{text}");
        }
    }

    #[test]
    fn chosen_control_keys_replace_the_defaults() {
        // The keys can be set only once per process, so this test runs itself again in a new one.
        const CHILD: &str = "REKEY_TEST_CONTROL_KEYS";
        if std::env::var_os(CHILD).is_some() {
            CONTROL_KEYS.set(ControlKeys { record: 0x76, stop: 0x77 }).unwrap();
            assert!(parse("on f8\nend").is_err());
            assert!(parse("on f10\nend").is_ok());
            return;
        }
        let name = "script::tests::chosen_control_keys_replace_the_defaults";
        let mut child = std::process::Command::new(std::env::current_exe().unwrap());
        let output = child.args(["--exact", name]).env(CHILD, "1").output().unwrap();
        let text = String::from_utf8_lossy(&output.stdout);
        assert!(output.status.success() && text.contains("1 passed"), "{text}");
    }

    #[test]
    fn a_hotkey_can_use_swapped_modifiers() {
        assert!(parse("remap capslock ctrl\nremap ctrl capslock\non ctrl+x\nend").is_ok());
    }

    #[test]
    fn only_the_chosen_control_keys_are_off_limits() {
        let keys = ControlKeys { record: 0x76, stop: 0x77 };
        assert_eq!(keys.check_trigger(0x77), Err("f8 controls rekey, so scripts can't take it over".into()));
        assert!(keys.check_trigger(0x76).is_err());
        assert!(keys.check_trigger(0x78).is_ok() && keys.check_trigger(0x79).is_ok());
    }

    #[test]
    fn errors_name_the_line() {
        for (text, error) in [
            ("wait 1\ndown foo", "Line 2: unknown key 'foo'"),
            ("wait 1 +", "Line 1: expected a value"),
            ("move 1", "Line 1: move needs x and y. Put math in parentheses: move (x + 10) y"),
            ("move 1 2 3 4", "Line 1: move needs x and y. Put math in parentheses: move (x + 10) y"),
            ("press foo", "Line 1: unknown key 'foo'"),
            ("for i", "Line 1: 'for' looks like this: for i in 1..10"),
            ("for 5 in 1..3\nend", "Line 1: 'for' looks like this: for i in 1..10"),
            ("for wait in 1..3\nend", "Line 1: 'for' looks like this: for i in 1..10"),
            ("jump", "Line 1: can't understand 'jump'"),
            ("wait = 5", "Line 1: unexpected '='"),
            ("if 1\nbreak\nend", "Line 2: 'break' only works inside repeat, while and for"),
            ("if held(foo)\nend", "Line 1: unknown key 'foo'"),
            ("if held(f9)\nend", "Line 1: f9 controls rekey, so scripts can't take it over"),
            ("on ctrl+shift+x\nend\non shift+ctrl+x\nend", "Line 3: there already is a hotkey 'shift+ctrl+x'"),
            ("remap a b\nremap a c", "Line 2: 'a' is already remapped"),
            ("on x\nswich(2, 5)\nend", "Line 2: unknown function 'swich'"),
            ("if 0\nx = 1 + f(f())\nend\nfunction f(a)\nend", "Line 2: 'f' takes 1 value(s), but got 0"),
            ("remap a b\non a\nend", "Line 2: this hotkey never runs, because 'a' is remapped"),
            ("on ctrl+a\nend\nremap ctrl b", "Line 1: this hotkey never runs, because 'ctrl' is remapped"),
            ("timing 5", "Line 1: timing needs a hold and a gap in milliseconds: timing 20 20"),
            ("press(1 2) a", "Line 1: write type(hold gap) or press(hold), in milliseconds: type(10 5) hello"),
            ("type(1 2 3) a", "Line 1: write type(hold gap) or press(hold), in milliseconds: type(10 5) hello"),
            ("type(1 a", "Line 1: missing ')'"),
            ("return 1", "Line 1: 'return' only works inside a function"),
            ("function f(1)\nend", "Line 1: 'function' looks like this: function add(a, b)"),
            ("function wait(a)\nend", "Line 1: 'function' looks like this: function add(a, b)"),
            ("function f()\nend\nfunction f()\nend", "Line 3: there already is a function 'f'"),
            ("f(1) + 2", "Line 1: can't understand 'f(1) + 2'"),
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
            assert_eq!(Some(error_line(error)), error[5..].split(':').next().map(|n| n.parse().ok()), "{error}");
        }
        assert_eq!(error_line("Line 120: unknown key ':'"), Some(120));
        assert_eq!(error_line("Input line 3: can't understand 'jump'"), None);
        assert_eq!(error_line("Can't watch input: denied"), None);
    }
}
