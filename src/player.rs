//! Runs a parsed script. Knows nothing about Windows, so it can be tested anywhere.

use crate::script::{Cmd, Key};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::sleep;
use std::time::{Duration, Instant};

#[derive(Debug, PartialEq)]
pub enum Action<'a> {
    Key(Key, bool),
    Move(i32, i32),
    /// Wheel delta, 120 per notch.
    Scroll(i32),
    HScroll(i32),
    Type(&'a str),
}

pub struct Player<'a> {
    stop: &'a AtomicBool,
    send: &'a mut dyn FnMut(Action) -> Result<(), String>,
    /// When the next command is due. Waits add to this, so timing errors don't build up.
    due: Instant,
    held: Vec<Key>,
}

impl<'a> Player<'a> {
    pub fn new(stop: &'a AtomicBool, send: &'a mut dyn FnMut(Action) -> Result<(), String>) -> Self {
        Player { stop, send, due: Instant::now(), held: Vec::new() }
    }

    pub fn play(&mut self, cmds: &[Cmd]) -> Result<(), String> {
        let result = self.run(cmds);
        // Never leave keys stuck down, even if the script was stopped halfway.
        let held = std::mem::take(&mut self.held);
        let released = held.iter().rev().try_for_each(|&key| (self.send)(Action::Key(key, false)));
        result.and(released)
    }

    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    fn run(&mut self, cmds: &[Cmd]) -> Result<(), String> {
        for cmd in cmds {
            if self.stopped() {
                break;
            }
            match cmd {
                Cmd::Move(x, y) => (self.send)(Action::Move(*x, *y))?,
                Cmd::Down(key) => self.key(*key, true)?,
                Cmd::Up(key) => self.key(*key, false)?,
                Cmd::Scroll(delta) => (self.send)(Action::Scroll(*delta))?,
                Cmd::HScroll(delta) => (self.send)(Action::HScroll(*delta))?,
                Cmd::Type(text) => (self.send)(Action::Type(text))?,
                Cmd::Wait(ms) => self.wait(*ms),
                Cmd::Repeat(count, body) => {
                    let mut done = 0;
                    while count.is_none_or(|n| done < n) && !self.stopped() {
                        self.run(body)?;
                        done = done.saturating_add(1);
                    }
                }
            }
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

    fn wait(&mut self, ms: u32) {
        self.due += Duration::from_millis(ms.into());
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
        let mut sent = Vec::new();
        let mut send = |action: Action| {
            sent.push(format!("{action:?}"));
            Ok(())
        };
        Player::new(&AtomicBool::new(false), &mut send).play(&parse(text).unwrap()).unwrap();
        sent
    }

    #[test]
    fn releases_held_keys_at_the_end() {
        assert_eq!(
            play("down shift\ndown a\nup a"),
            ["Key(160, true)", "Key(65, true)", "Key(65, false)", "Key(160, false)"]
        );
    }

    #[test]
    fn repeats() {
        assert_eq!(play("repeat 2\nmove 1 2\nend\ntype x"), ["Move(1, 2)", "Move(1, 2)", "Type(\"x\")"]);
    }
}
