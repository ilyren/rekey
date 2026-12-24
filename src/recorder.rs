//! Turns recorded input into script text.

use crate::script::{Key, key_name};
use std::collections::HashSet;

/// Keys and clicks held longer than this are written as down and up.
const TAP_MS: u64 = 300;
/// Longest shortcut, from the first key down to the last key up.
const COMBO_MS: u64 = 1000;
/// A longer pause than this starts a new `type` line.
const TYPING_PAUSE_MS: u64 = 500;
/// Wheel turns closer together than this become one.
const SCROLL_PAUSE_MS: u64 = 150;
/// Moves further apart than this are jumps, not part of one path.
const MOVE_PAUSE_MS: u64 = 100;
/// How far a glide may stray from the recorded path, in pixels.
const PATH_TOLERANCE: f64 = 8.0;
/// `press` takes this long to play.
const PRESS_MS: u64 = 20;

#[derive(Clone, Copy)]
enum Event {
    Move(i32, i32),
    /// The key and the character it typed.
    Down(Key, Option<char>),
    Up(Key),
    /// Wheel delta, and whether it was sideways.
    Scroll(i32, bool),
}
use Event::*;

/// Script lines with the time they cover in the recording.
struct Step {
    start: u64,
    end: u64,
    text: String,
}

/// Times are milliseconds since any fixed point.
pub struct Recorder {
    move_interval: u64,
    /// Record how far the mouse moves instead of where it is.
    relative: bool,
    /// Relative moves added up, so they thin out and glide like positions do.
    travelled: (i32, i32),
    events: Vec<(u64, Event)>,
    held: HashSet<Key>,
    last_move: Option<(u64, i32, i32)>,
    /// Newest move not kept yet.
    pending: Option<(u64, i32, i32)>,
}

impl Recorder {
    pub fn new(moves_per_second: u64, relative: bool) -> Self {
        Recorder {
            move_interval: 1000 / moves_per_second.clamp(1, 1000),
            relative,
            travelled: (0, 0),
            events: Vec::new(),
            held: HashSet::new(),
            last_move: None,
            pending: None,
        }
    }

    pub fn is_held(&self, key: Key) -> bool {
        self.held.contains(&key)
    }

    pub fn mouse_move(&mut self, t: u64, x: i32, y: i32) {
        if !self.relative {
            self.add_move(t, x, y);
        }
    }

    pub fn mouse_move_by(&mut self, t: u64, dx: i32, dy: i32) {
        self.travelled = (self.travelled.0 + dx, self.travelled.1 + dy);
        self.add_move(t, self.travelled.0, self.travelled.1);
    }

    fn add_move(&mut self, t: u64, x: i32, y: i32) {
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
        self.key(t, button, down, None);
    }

    pub fn scroll(&mut self, t: u64, x: i32, y: i32, delta: i16, sideways: bool) {
        self.move_to(t, x, y);
        self.events.push((t, Scroll(delta.into(), sideways)));
    }

    pub fn key(&mut self, t: u64, key: Key, down: bool, typed: Option<char>) {
        let changed = if down { self.held.insert(key) } else { self.held.remove(&key) };
        // Keep auto-repeat (held backspace needs it), except for modifiers and games where it is only noise.
        // An "up" without a "down" is left over from before the recording started.
        if !changed && (!down || is_modifier(key) || self.relative) {
            return;
        }
        self.flush_move();
        self.events.push((t, if down { Down(key, typed) } else { Up(key) }));
    }

    fn move_to(&mut self, t: u64, x: i32, y: i32) {
        self.flush_move();
        if !self.relative && self.last_move.is_none_or(|l| (l.1, l.2) != (x, y)) {
            self.pending = Some((t, x, y));
            self.flush_move();
        }
    }

    fn flush_move(&mut self) {
        if let Some((t, x, y)) = self.pending.take() {
            self.last_move = Some((t, x, y));
            self.events.push((t, Move(x, y)));
        }
    }

    /// `exact` keeps every event and its timing. Otherwise the script is made short and readable.
    pub fn finish(mut self, exact: bool) -> String {
        self.flush_move();
        let steps = if exact { self.exact_steps() } else { self.tidy_steps() };
        let mut out = String::new();
        let mut now = steps.first().map_or(0, |s| s.start);
        for step in steps {
            let mut wait = step.start.saturating_sub(now);
            if !exact {
                // The rest carries over to the next wait.
                wait -= wait % 10;
            }
            if wait > 0 {
                out += &format!("wait {wait}\n");
            }
            now += wait + (step.end - step.start);
            out += &step.text;
            out.push('\n');
        }
        out
    }

    fn exact_steps(&self) -> Vec<Step> {
        let mut from = (0, 0);
        let step = |&(t, event): &(u64, Event)| Step { start: t, end: t, text: self.line(event, &mut from) };
        self.events.iter().map(step).collect()
    }

    fn tidy_steps(&self) -> Vec<Step> {
        let events = &self.events;
        let mut used = vec![false; events.len()];
        let mut steps = Vec::new();
        let mut held = HashSet::new();
        let mut from = (0, 0);
        for i in 0..events.len() {
            if !used[i]
                && matches!(events[i].1, Down(..))
                && let Some(step) = self.typing(i, &mut used)
            {
                steps.push(step);
            }
            // `typing` leaves a modifier that stays held for us to write after the text.
            if used[i] {
                continue;
            }
            let (t, event) = events[i];
            let mut step = Step { start: t, end: t, text: String::new() };
            if !matches!(event, Move(..)) {
                step.text = self.line(event, &mut from);
            }
            match event {
                Move(..) => {
                    let last = self.path_end(i);
                    if let Some((t0, Move(..))) = i.checked_sub(1).map(|p| events[p])
                        && t - t0 <= MOVE_PAUSE_MS
                        && events[last].0 > t0
                    {
                        used[i..=last].fill(true);
                        let end = events[last].0;
                        step = Step {
                            start: t0,
                            end,
                            text: format!("{} {}", self.line(events[last].1, &mut from), end - t0),
                        };
                    } else {
                        step.text = self.line(event, &mut from);
                    }
                }
                Scroll(mut total, sideways) => {
                    for j in i + 1..events.len() {
                        match events[j] {
                            (t, Scroll(delta, s))
                                if s == sideways
                                    && delta.signum() == total.signum()
                                    && t - step.end <= SCROLL_PAUSE_MS =>
                            {
                                total += delta;
                                step.end = t;
                                used[j] = true;
                            }
                            _ => break,
                        }
                    }
                    step.text = self.line(Scroll(total, sideways), &mut from);
                }
                Down(key, _) if held.contains(&key) => {
                    let same = |j: &usize| matches!(events[*j].1, Down(k, _) if k == key);
                    let last = (i..events.len()).take_while(same).last().unwrap_or(i);
                    let count = last - i + 1;
                    if count > 2 {
                        used[i..=last].fill(true);
                        let every = (events[last].0 - t) / (count as u64 - 1);
                        step.end = t + every * count as u64;
                        step.text = format!("repeat {count}\n  {}\n  wait {every}\nend", step.text);
                    }
                }
                Down(key, _) => {
                    if let Some(keys) = self.press(i, &mut used) {
                        step.end = t + PRESS_MS;
                        step.text = format!("press {}", keys.join("+"));
                    } else {
                        held.insert(key);
                    }
                }
                Up(key) => _ = held.remove(&key),
            }
            steps.push(step);
        }
        steps
    }

    /// `from` is where the previous move ended.
    fn line(&self, event: Event, from: &mut (i32, i32)) -> String {
        match event {
            Move(x, y) => {
                let (x0, y0) = std::mem::replace(from, (x, y));
                if self.relative { format!("moveby {} {}", x - x0, y - y0) } else { format!("move {x} {y}") }
            }
            Down(key, _) => format!("down {}", key_name(key)),
            Up(key) => format!("up {}", key_name(key)),
            Scroll(delta, sideways) => {
                format!("{} {}", if sideways { "hscroll" } else { "scroll" }, f64::from(delta) / 120.0)
            }
        }
    }

    /// Where the key pressed at `i` goes up, unless it is held long enough to matter.
    fn tap(&self, i: usize) -> Option<usize> {
        let (start, Down(key, _)) = self.events[i] else { return None };
        for (j, &(t, event)) in self.events.iter().enumerate().skip(i + 1) {
            match event {
                _ if t - start > TAP_MS => return None,
                Down(k, _) if k == key => return None,
                Up(k) if k == key => return Some(j),
                _ => {}
            }
        }
        None
    }

    /// Two or more characters typed from event `i` on.
    fn typing(&self, i: usize, used: &mut [bool]) -> Option<Step> {
        let mut text = String::new();
        let mut taken = Vec::new();
        // Shift and AltGr are part of the characters: key, down, up.
        let mut modifiers: Vec<(Key, usize, Option<usize>)> = Vec::new();
        let (start, mut last, mut end, mut last_char) = (self.events[i].0, self.events[i].0, 0, i);
        for j in i..self.events.len() {
            if used[j] || taken.contains(&j) {
                continue;
            }
            let (t, event) = self.events[j];
            if t - last > TYPING_PAUSE_MS {
                break;
            }
            match event {
                Down(_, Some(c)) => {
                    let Some(up) = self.tap(j) else { break };
                    text.push(c);
                    taken.extend([j, up]);
                    (end, last_char) = (t, j);
                }
                Down(key @ (0xA0 | 0x1A1 | 0xA2 | 0x1A5), _) => modifiers.push((key, j, None)),
                Up(key) => {
                    let open = modifiers.iter_mut().find(|m| m.0 == key && m.2.is_none());
                    let Some(open) = open else { break };
                    open.2 = Some(j);
                }
                _ => break,
            }
            last = t;
        }
        if text.chars().count() < 2 {
            return None;
        }
        for (_, down, up) in modifiers {
            if let Some(up) = up
                && down < last_char
            {
                taken.extend([down, up]);
            }
        }
        taken.iter().for_each(|&j| used[j] = true);
        Some(Step { start, end, text: format!("type {}", text.replace('{', "{{")) })
    }

    /// The keys of a tap or shortcut starting at `i`, for `press`.
    fn press(&self, i: usize, used: &mut [bool]) -> Option<Vec<String>> {
        let (start, Down(first, _)) = self.events[i] else { return None };
        let mut keys = vec![first];
        let mut taken = vec![i];
        let is_mouse = first <= 6;
        if !is_modifier(first) && !is_mouse {
            // Fast typing overlaps keys, so other input may come before this one goes up.
            taken.push(self.tap(i)?);
        } else {
            let mut rest = (i + 1..self.events.len()).filter(|&j| !used[j]);
            let mut last_down = i;
            let mut down = keys.clone();
            while !down.is_empty() {
                let j = rest.next()?;
                match self.events[j].1 {
                    Down(k, _) if down.len() == keys.len() && keys.iter().all(|&k| is_modifier(k)) => {
                        keys.push(k);
                        down.push(k);
                        last_down = j;
                    }
                    Up(k) if down.contains(&k) => down.retain(|&d| d != k),
                    _ => return None,
                }
                taken.push(j);
            }
            self.tap(last_down)?;
            if self.events[*taken.last()?].0 - start > COMBO_MS {
                return None;
            }
        }
        taken.iter().for_each(|&j| used[j] = true);
        Some(keys.into_iter().map(key_name).collect())
    }

    /// The last move that one steady glide, from the move before `i`, can reach while staying near the path.
    fn path_end(&self, i: usize) -> usize {
        let point = |j: usize| match self.events[j] {
            (t, Move(x, y)) => Some((t as f64, f64::from(x), f64::from(y))),
            _ => None,
        };
        let Some((t0, x0, y0)) = i.checked_sub(1).and_then(point) else { return i };
        let mut end = i;
        // shortcut: at most 100 moves per glide, which keeps the check below from going quadratic
        for j in i + 1..self.events.len().min(i + 100) {
            let Some((t1, x1, y1)) = point(j) else { break };
            let near = |k: usize| {
                point(k).is_some_and(|(t, x, y)| {
                    let part = (t - t0) / (t1 - t0).max(1.0);
                    (x0 + (x1 - x0) * part - x).hypot(y0 + (y1 - y0) * part - y) <= PATH_TOLERANCE
                })
            };
            if self.events[j].0 - self.events[j - 1].0 > MOVE_PAUSE_MS || !(i..j).all(near) {
                break;
            }
            end = j;
        }
        end
    }
}

fn is_modifier(key: Key) -> bool {
    matches!(key & 0xFF, 0xA0..=0xA5 | 0x5B | 0x5C)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::script::parse;

    const SHIFT: Key = 0xA0;
    const CTRL: Key = 0xA2;
    const ENTER: Key = 0x0D;

    /// Presses keys from a list such as "+h -h", 40 ms apart. Capitals are typed characters.
    fn keys(r: &mut Recorder, start: u64, list: &str) {
        for (i, word) in list.split(' ').enumerate() {
            let (key, typed) = match &word[1..] {
                "shift" => (SHIFT, None),
                "ctrl" => (CTRL, None),
                "enter" => (ENTER, None),
                "left" => (0x125, None),
                c => (c.to_uppercase().as_bytes()[0].into(), if r.is_held(CTRL) { None } else { c.chars().next() }),
            };
            r.key(start + i as u64 * 40, key, word.starts_with('+'), typed);
        }
    }

    fn tidy(list: &str) -> String {
        let mut r = Recorder::new(10, false);
        keys(&mut r, 0, list);
        let text = r.finish(false);
        assert!(parse(&text).is_ok(), "{text}");
        text
    }

    #[test]
    fn typing_hello_five_times_is_short() {
        let mut r = Recorder::new(10, false);
        for i in 0..5 {
            // The last letter overlaps with Enter, as in real fast typing.
            keys(&mut r, i * 1000, "+h +e -h -e +l -l +l -l +o +enter -o -enter");
        }
        let hello = "type hello\nwait 40\npress enter\n";
        assert_eq!(r.finish(false), [hello; 5].join("wait 620\n"));
    }

    #[test]
    fn shortcuts() {
        assert_eq!(tidy("+ctrl +c -c -ctrl"), "press ctrl+c\n");
        assert_eq!(tidy("+ctrl +shift +c -ctrl -c -shift"), "press ctrl+shift+c\n");
        assert_eq!(
            tidy("+ctrl +c -c +v -v -ctrl"),
            "down ctrl\nwait 40\npress c\nwait 60\npress v\nwait 60\nup ctrl\n"
        );
    }

    #[test]
    fn shift_is_part_of_the_text_unless_it_stays_held() {
        assert_eq!(tidy("+shift +H -H -shift +i -i"), "type Hi\n");
        assert_eq!(
            tidy("+a -a +shift +B -B +left -left +left -left -shift"),
            "type aB\ndown shift\nwait 80\npress left\nwait 60\npress left\nwait 60\nup shift\n"
        );
    }

    #[test]
    fn held_keys_stay_held() {
        let mut r = Recorder::new(10, false);
        r.key(0, 0x57, true, Some('w'));
        for t in [500, 530, 560, 590] {
            r.key(t, 0x57, true, Some('w'));
        }
        r.key(620, 0x57, false, None);
        assert_eq!(r.finish(false), "down w\nwait 500\nrepeat 4\n  down w\n  wait 30\nend\nup w\n");
    }

    #[test]
    fn a_click_is_a_press_but_a_drag_is_not() {
        let mut r = Recorder::new(10, false);
        r.mouse_button(0, 5, 5, 1, true);
        r.mouse_button(80, 5, 5, 1, false);
        r.mouse_button(500, 5, 5, 1, true);
        r.mouse_button(600, 90, 5, 1, false);
        assert_eq!(
            r.finish(false),
            "move 5 5\npress mouseleft\nwait 480\ndown mouseleft\nwait 100\nmove 90 5\nup mouseleft\n"
        );
    }

    #[test]
    fn a_steady_path_is_one_glide_and_a_corner_splits_it() {
        let mut r = Recorder::new(100, false);
        for i in 0..=20 {
            r.mouse_move(i * 10, i as i32 * 10, 0);
        }
        for i in 1..=20 {
            r.mouse_move(200 + i * 10, 200, i as i32 * 10);
        }
        r.mouse_button(400, 200, 200, 1, true);
        let text = r.finish(false);
        assert!(text.lines().count() <= 5, "{text}");
        assert!(text.contains("move 200 200 "), "{text}");
    }

    #[test]
    fn relative_moves_add_up_to_the_whole_distance() {
        for exact in [true, false] {
            let mut r = Recorder::new(50, true);
            for i in 0..100 {
                r.mouse_move(i * 3, 999, 999);
                r.mouse_move_by(i * 3, 2, if i % 2 == 0 { 1 } else { -2 });
            }
            r.mouse_button(300, 999, 999, 1, true);
            r.mouse_button(350, 999, 999, 1, false);
            let text = r.finish(exact);
            let sum = |n: usize| -> i32 {
                let moves = text.lines().filter_map(|l| l.strip_prefix("moveby "));
                moves.map(|l| l.split(' ').nth(n).unwrap().parse::<i32>().unwrap()).sum()
            };
            assert_eq!((sum(0), sum(1)), (200, -50), "{text}");
            assert!(!text.contains("move 9"), "{text}");
        }
    }

    #[test]
    fn scrolling_adds_up() {
        let mut r = Recorder::new(10, false);
        for t in [0, 50, 100] {
            r.scroll(t, 1, 1, -120, false);
        }
        r.scroll(110, 1, 1, 60, true);
        assert_eq!(r.finish(false), "move 1 1\nscroll -3\nwait 10\nhscroll 0.5\n");
    }

    #[test]
    fn exact_thins_moves_but_keeps_the_last_one_before_a_click() {
        let mut r = Recorder::new(10, false);
        r.mouse_move(0, 0, 0);
        r.mouse_move(10, 1, 1);
        r.mouse_move(20, 2, 2);
        r.mouse_button(50, 2, 2, 1, true);
        r.mouse_button(60, 3, 3, 1, false);
        let text = r.finish(true);
        assert_eq!(text, "move 0 0\nwait 20\nmove 2 2\nwait 30\ndown mouseleft\nwait 10\nmove 3 3\nup mouseleft\n");
        assert!(parse(&text).is_ok());
    }

    #[test]
    fn keeps_the_position_where_the_mouse_rested() {
        let mut r = Recorder::new(10, false);
        r.mouse_move(0, 0, 0);
        r.mouse_move(50, 5, 5);
        r.mouse_move(1000, 9, 9);
        assert_eq!(r.finish(true), "move 0 0\nwait 50\nmove 5 5\nwait 950\nmove 9 9\n");
    }

    #[test]
    fn drops_stray_ups_and_modifier_repeat_only() {
        let mut r = Recorder::new(10, false);
        r.key(0, ENTER, false, None);
        r.key(0, SHIFT, true, None);
        r.key(0, SHIFT, true, None);
        r.key(0, 0x41, true, Some('A'));
        r.key(0, 0x41, true, Some('A'));
        r.key(0, 0x41, false, None);
        assert_eq!(r.finish(true), "down shift\ndown a\ndown a\nup a\n");
    }
}
