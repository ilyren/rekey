//! Runs a parsed script. Knows nothing about Windows, so it can be tested anywhere.

use crate::expr::{Expr, Value, Vars};
use crate::script::{Cmd, Key};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::sleep;
use std::time::{Duration, Instant};

#[derive(Debug, PartialEq)]
pub enum Action<'a> {
    Key(Key, bool),
    Move(i32, i32),
    MoveBy(i32, i32),
    /// Wheel delta, 120 per notch.
    Scroll(i32),
    HScroll(i32),
    Type(&'a str),
}

/// Lateness up to this is made up for by shortening the next waits.
const MAX_CATCH_UP: Duration = Duration::from_millis(50);
/// Shortest pass of an endless loop, so an empty one can't eat a whole CPU core.
const MIN_PASS: Duration = Duration::from_millis(1);

/// Time between the steps of a glide.
const GLIDE_STEP_MS: f64 = 8.0;

pub struct Player<'a> {
    stop: &'a AtomicBool,
    send: &'a mut dyn FnMut(Action) -> Result<(), String>,
    cursor: fn() -> (i32, i32),
    /// When the next command is due. Waits add to this, so timing errors don't build up.
    due: Instant,
    held: Vec<Key>,
    vars: Vars,
    /// The line being run, for error messages.
    line: usize,
}

impl<'a> Player<'a> {
    pub fn new(
        stop: &'a AtomicBool,
        send: &'a mut dyn FnMut(Action) -> Result<(), String>,
        cursor: fn() -> (i32, i32),
    ) -> Self {
        Player { stop, send, cursor, due: Instant::now(), held: Vec::new(), vars: Vars::new(), line: 0 }
    }

    pub fn play(&mut self, script: &[(usize, Cmd)]) -> Result<(), String> {
        let result = self.run(script).map_err(|e| format!("Line {}: {e}", self.line));
        // Never leave keys stuck down, even if the script was stopped halfway.
        let held = std::mem::take(&mut self.held);
        let released = held.iter().rev().try_for_each(|&key| (self.send)(Action::Key(key, false)));
        result.and(released)
    }

    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    fn run(&mut self, block: &[(usize, Cmd)]) -> Result<(), String> {
        for (line, cmd) in block {
            if self.stopped() {
                break;
            }
            self.line = *line;
            match cmd {
                Cmd::Set(name, value) => {
                    let value = value.eval(&self.vars)?;
                    self.vars.insert(name.clone(), value);
                }
                Cmd::Move(x, y, ms) => self.glide(x, y, ms.as_ref(), false)?,
                Cmd::MoveBy(x, y, ms) => self.glide(x, y, ms.as_ref(), true)?,
                Cmd::Down(key) => self.key(*key, true)?,
                Cmd::Up(key) => self.key(*key, false)?,
                Cmd::Scroll(notches) => {
                    let delta = self.num(notches)? * 120.0;
                    (self.send)(Action::Scroll(delta.round() as i32))?;
                }
                Cmd::HScroll(notches) => {
                    let delta = self.num(notches)? * 120.0;
                    (self.send)(Action::HScroll(delta.round() as i32))?;
                }
                Cmd::Type(text) => (self.send)(Action::Type(&text.eval(&self.vars)?.to_string()))?,
                Cmd::Wait(ms) => {
                    let ms = self.ms(ms)?;
                    self.wait(ms);
                }
                Cmd::Repeat(None, body) => {
                    while !self.stopped() {
                        self.endless_pass(body)?;
                    }
                }
                Cmd::While(condition, body) => {
                    while !self.stopped() && condition.eval(&self.vars)?.is_true() {
                        self.endless_pass(body)?;
                        self.line = *line;
                    }
                }
                Cmd::For(name, range, body) => {
                    let (mut i, last) = range.range(&self.vars)?;
                    while i <= last && !self.stopped() {
                        self.vars.insert(name.clone(), Value::Num(i));
                        self.run(body)?;
                        i += 1.0;
                    }
                }
                Cmd::If(branches) => {
                    for (condition, body) in branches {
                        if condition.eval(&self.vars)?.is_true() {
                            self.run(body)?;
                            break;
                        }
                    }
                }
                Cmd::Repeat(Some(count), body) => {
                    let count = self.num(count)? as u64;
                    for _ in 0..count {
                        if self.stopped() {
                            break;
                        }
                        self.run(body)?;
                    }
                }
            }
        }
        Ok(())
    }

    fn num(&self, expr: &Expr) -> Result<f64, String> {
        expr.eval(&self.vars)?.num()
    }

    fn ms(&self, expr: &Expr) -> Result<f64, String> {
        match self.num(expr)? {
            ms if ms < 0.0 => Err(format!("can't wait {ms} ms")),
            ms => Ok(ms),
        }
    }

    fn glide(&mut self, x: &Expr, y: &Expr, ms: Option<&Expr>, relative: bool) -> Result<(), String> {
        let (x, y) = (self.num(x)?, self.num(y)?);
        let ms = ms.map_or(Ok(0.0), |ms| self.ms(ms))?;
        let (x0, y0) = if relative || ms == 0.0 { (0, 0) } else { (self.cursor)() };
        let steps = (ms / GLIDE_STEP_MS).ceil().max(1.0) as u64;
        let mut last = (0, 0);
        for step in 1..=steps {
            if ms > 0.0 {
                self.wait(ms / steps as f64);
            }
            if self.stopped() {
                break;
            }
            let part = step as f64 / steps as f64;
            let between = |from: i32, to: f64| (f64::from(from) + (to - f64::from(from)) * part).round() as i32;
            let at = (between(x0, x), between(y0, y));
            (self.send)(if relative {
                Action::MoveBy(at.0 - last.0, at.1 - last.1)
            } else {
                Action::Move(at.0, at.1)
            })?;
            last = at;
        }
        Ok(())
    }

    fn endless_pass(&mut self, body: &[(usize, Cmd)]) -> Result<(), String> {
        let start = Instant::now();
        self.run(body)?;
        if start.elapsed() < MIN_PASS {
            sleep(MIN_PASS);
            self.due = Instant::now();
        }
        Ok(())
    }

    fn key(&mut self, key: Key, down: bool) -> Result<(), String> {
        (self.send)(Action::Key(key, down))?;
        self.held.retain(|&k| k != key);
        if down {
            self.held.push(key);
        }
        Ok(())
    }

    fn wait(&mut self, ms: f64) {
        let now = Instant::now();
        if now > self.due + MAX_CATCH_UP {
            self.due = now;
        }
        // Longer than 49 days is as good as forever, and can't overflow.
        self.due += Duration::from_secs_f64(ms.min(u32::MAX.into()) / 1000.0);
        while !self.stopped() {
            let left = self.due.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            sleep(left.min(Duration::from_millis(50)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::script::parse;

    /// Runs a script and lists what it sent.
    fn play(text: &str) -> Vec<String> {
        try_play(text).unwrap()
    }

    fn try_play(text: &str) -> Result<Vec<String>, String> {
        let mut sent = Vec::new();
        let mut send = |action: Action| {
            sent.push(format!("{action:?}"));
            Ok(())
        };
        Player::new(&AtomicBool::new(false), &mut send, || (100, 0)).play(&parse(text)?)?;
        Ok(sent)
    }

    #[test]
    fn releases_held_keys_at_the_end() {
        assert_eq!(
            play("down shift\ndown a\nup a"),
            ["Key(160, true)", "Key(65, true)", "Key(65, false)", "Key(160, false)"]
        );
    }

    #[test]
    fn runs_a_handwritten_script() {
        let text = "# demo\r\n\r\n  MOVE -10 20 # comment\r\npress ctrl+c\r\nscroll -0.5\r\nhscroll 1\r\ntype hi  #1 {{x} \r\n";
        assert_eq!(
            play(text),
            [
                "Move(-10, 20)",
                "Key(162, true)",
                "Key(67, true)",
                "Key(67, false)",
                "Key(162, false)",
                "Scroll(-60)",
                "HScroll(120)",
                "Type(\"hi  #1 {x} \")",
            ]
        );
    }

    #[test]
    fn glides() {
        assert_eq!(play("move 40 20 16"), ["Move(70, 10)", "Move(40, 20)"]);
        // The rounded steps still add up to exactly 10 and -3.
        assert_eq!(play("moveby 10 -3 24"), ["MoveBy(3, -1)", "MoveBy(4, -1)", "MoveBy(3, -1)"]);
        assert_eq!(play("moveby 5 5"), ["MoveBy(5, 5)"]);
    }

    #[test]
    fn variables() {
        let text = "x=5 # five\nname = \"a # b\"\nrepeat 2\nx = x * 2\nend\nmove (x + 1) -x\ntype {name}: {x}";
        assert_eq!(play(text), ["Move(21, -20)", "Type(\"a # b: 20\")"]);
    }

    #[test]
    fn if_picks_the_first_true_branch() {
        let text = "for i in 1..4\nif i == 1\ntype one\nelse if i in 2..3\ntype some\nelse\ntype many\nend\nend";
        assert_eq!(play(text), ["Type(\"one\")", "Type(\"some\")", "Type(\"some\")", "Type(\"many\")"]);
        assert!(play("if 0\ntype a\nend").is_empty());
    }

    #[test]
    fn while_runs_until_its_condition_fails() {
        assert_eq!(play("x = 0\nwhile x < 2\nx = x + 1\nend\ntype {x}"), ["Type(\"2\")"]);
        assert_eq!(try_play("x = 1\nwhile x < y\nend"), Err("Line 2: unknown variable 'y'".into()));
    }

    #[test]
    fn errors_while_running_name_the_line() {
        assert_eq!(try_play("x = 1\ntype {y}"), Err("Line 2: unknown variable 'y'".into()));
        assert_eq!(try_play("repeat 1\nwait 0 - 5\nend"), Err("Line 2: can't wait -5 ms".into()));
    }

    /// Runs a script whose every action takes `slow` ms, and returns the total time.
    fn time(text: &str, slow: u64) -> u128 {
        let start = Instant::now();
        let mut send = |_: Action| {
            sleep(Duration::from_millis(slow));
            Ok(())
        };
        Player::new(&AtomicBool::new(false), &mut send, || (0, 0)).play(&parse(text).unwrap()).unwrap();
        start.elapsed().as_millis()
    }

    #[test]
    fn a_late_command_shortens_the_next_wait() {
        // 5 x 40 plus the last action. Without catching up it would be 5 x 60.
        let ms = time("repeat 5\nwait 40\nmove 1 1\nend", 20);
        assert!((220..280).contains(&ms), "{ms}");
    }

    #[test]
    fn a_long_stall_does_not_swallow_the_next_wait() {
        assert!(time("move 1 1\nwait 30", 100) >= 130);
    }

    #[test]
    fn endless_loops_take_at_least_1ms_per_pass() {
        let (stop, start, mut passes) = (AtomicBool::new(false), Instant::now(), 0);
        let mut send = |_: Action| {
            passes += 1;
            stop.store(start.elapsed() > Duration::from_millis(100), Ordering::Relaxed);
            Ok(())
        };
        Player::new(&stop, &mut send, || (0, 0)).play(&parse("repeat\nmove 1 1\nend").unwrap()).unwrap();
        assert!((2..=102).contains(&passes), "{passes}");
    }

    #[test]
    fn repeats() {
        assert_eq!(play("repeat 2\nmove 1 2\nend\ntype x"), ["Move(1, 2)", "Move(1, 2)", "Type(\"x\")"]);
    }
}
