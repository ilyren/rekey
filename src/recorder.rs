//! Turns recorded input into script text.

use crate::script::{Key, key_name};
use std::collections::HashSet;

/// Times are milliseconds since any fixed point.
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

    pub fn scroll(&mut self, t: u64, x: i32, y: i32, delta: i16, sideways: bool) {
        self.move_to(t, x, y);
        let name = if sideways { "hscroll" } else { "scroll" };
        self.push(t, &format!("{name} {}", f64::from(delta) / 120.0));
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
    use crate::script::parse;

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
    fn records_both_scroll_directions() {
        let mut r = Recorder::new(10);
        r.scroll(0, 1, 1, -120, false);
        r.scroll(0, 1, 1, 60, true);
        assert_eq!(r.finish(), "move 1 1\nscroll -1\nhscroll 0.5\n");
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
