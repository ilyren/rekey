//! Turns recorded input into script text.

use crate::keys::{
    ALT, CTRL, EXT, Key, RALT, RCTRL, RSHIFT, RWIN, SHIFT, WIN, is_modifier, is_mouse, is_numpad, key_name,
};
use crate::player::{GAP_MS, HOLD_MS};
use std::collections::HashSet;

/// Keys and clicks held longer than this are written as down and up.
const TAP_MS: u64 = 300;
/// Longest shortcut, from the first key down to the last key up.
const COMBO_MS: u64 = 1000;
/// A longer pause than this starts a new `type` line.
const TYPING_PAUSE_MS: u64 = 500;
/// Replaces the longest tap in relative recordings: games care how long keys are held.
const GAME_TAP_MS: u64 = 50;
/// Wheel turns closer together than this become one.
const SCROLL_PAUSE_MS: u64 = 150;
/// Moves further apart than this are jumps, not part of one path.
const MOVE_PAUSE_MS: u64 = 100;
/// How far a glide may stray from the recorded path, in pixels.
const PATH_TOLERANCE: f64 = 8.0;
/// `type` takes this long per character.
const CHARACTER_MS: u64 = (HOLD_MS + GAP_MS) as u64;
/// `press` takes this long to play.
const PRESS_MS: u64 = HOLD_MS as u64;
/// Most script lines with input that one repeat looks for.
const MAX_REPEAT_LINES: usize = 50;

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
    after_dead_key: bool,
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
            after_dead_key: false,
        }
    }

    /// Whether one of these keys is held.
    fn holds(&self, keys: &[Key]) -> bool {
        keys.iter().any(|key| self.held.contains(key))
    }

    /// The character that a key going down types, if it can be written as text. Call it before `key`.
    /// `translate` asks the keyboard layout, given Shift and AltGr. It returns the number of UTF-16 units, negative
    /// for a dead key, and the units.
    pub fn typed(&mut self, key: Key, translate: impl FnOnce(bool, bool) -> (i32, [u16; 8])) -> Option<char> {
        // Many programs give these other jobs than the same characters above the letters.
        if is_numpad(key) {
            self.after_dead_key = false;
            return None;
        }
        // Programs may send modifiers without EXT.
        let (shift, ctrl) = ([SHIFT, RSHIFT, RSHIFT & !EXT], [CTRL, RCTRL, RCTRL & !EXT]);
        // AltGr arrives as left Ctrl plus right Alt.
        let altgr = self.holds(&[CTRL]) && self.holds(&[RALT]);
        let shortcut = self.holds(&ctrl) || self.holds(&[ALT, RALT, RALT & !EXT]);
        if self.holds(&[WIN, RWIN, WIN & !EXT, RWIN & !EXT]) || shortcut && !altgr {
            return None;
        }
        let (len, text) = translate(self.holds(&shift), altgr);
        if len == 0 {
            return None;
        }
        // A dead key changes the next letter, so both have to be played as real keys.
        if std::mem::replace(&mut self.after_dead_key, len < 0) || len != 1 {
            return None;
        }
        char::from_u32(text[0].into()).filter(|c| !c.is_control())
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
        let mut lines = Vec::new();
        let mut now = steps.first().map_or(0, |s| s.start);
        for step in steps {
            let mut wait = step.start.saturating_sub(now);
            if !exact {
                // The rest carries over to the next wait.
                wait -= wait % 10;
            }
            now += wait + (step.end - step.start);
            lines.push((wait, step.text));
        }
        if !exact {
            lines = fold_repeats(lines);
        }
        let mut out = String::new();
        lines.iter().for_each(|(wait, text)| add_lines(&mut out, "", *wait, text));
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
                && let Some(step) = self.typing(i, &mut used, &held)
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
                // Auto-repeat of a held key.
                Down(key, _) if held.contains(&key) => {}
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
        let longest = if self.relative { GAME_TAP_MS } else { TAP_MS };
        for (j, &(t, event)) in self.events.iter().enumerate().skip(i + 1) {
            match event {
                _ if t - start > longest => return None,
                Down(k, _) if k == key => return None,
                Up(k) if k == key => return Some(j),
                // In games, keys that overlap do something else than one after the other.
                Down(..) | Up(_) | Scroll(..) if self.relative => return None,
                _ => {}
            }
        }
        None
    }

    /// The text typed from event `i` on. `held` keys are down since before, and not part of it.
    fn typing(&self, i: usize, used: &mut [bool], held: &HashSet<Key>) -> Option<Step> {
        // One key at a time, so every pause can be kept.
        if self.relative {
            return None;
        }
        let mut text = String::new();
        let mut taken = Vec::new();
        // Shift and AltGr are part of the characters: key, down, up.
        let mut modifiers: Vec<(Key, usize, Option<usize>)> = Vec::new();
        let (start, mut last, mut end, mut last_char) = (self.events[i].0, self.events[i].0, 0, i);
        for j in (i..self.events.len()).filter(|&j| !used[j]) {
            if taken.contains(&j) {
                continue;
            }
            let (t, event) = self.events[j];
            if t - last > TYPING_PAUSE_MS {
                break;
            }
            match event {
                Down(key, Some(c)) if !held.contains(&key) => {
                    let Some(up) = self.tap(j) else { break };
                    text.push(c);
                    taken.extend([j, up]);
                    (end, last_char) = (t, j);
                }
                Down(key @ (SHIFT | RSHIFT | CTRL | RALT), _) => modifiers.push((key, j, None)),
                Up(key) => {
                    let open = modifiers.iter_mut().find(|m| m.0 == key && m.2.is_none());
                    let Some(open) = open else { break };
                    open.2 = Some(j);
                }
                _ => break,
            }
            last = t;
        }
        // Spaces alone would be an empty looking line. `press space` is clearer.
        if text.trim().is_empty() {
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
        let length = text.chars().count() as u64;
        Some(Step { start, end: end.max(start + length * CHARACTER_MS), text: type_line(&text) })
    }

    /// The keys of a tap or shortcut starting at `i`, for `press`.
    fn press(&self, i: usize, used: &mut [bool]) -> Option<Vec<String>> {
        let (start, Down(first, _)) = self.events[i] else { return None };
        let mut keys = vec![first];
        let mut taken = vec![i];
        if self.relative || !is_modifier(first) && !is_mouse(first) {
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

fn type_line(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let line = |part: &[char]| format!("type {}", part.iter().collect::<String>().replace('{', "{{"));
    // Fold 25252525 into a repeat of 25, but leave short words and "aaaaaaaa" alone.
    let unit = (1..=chars.len() / 4).find(|&n| chars.len().is_multiple_of(n) && chars[n..] == chars[..chars.len() - n]);
    match unit {
        Some(n) if n > 1 => format!("repeat {}\n  {}\nend", chars.len() / n, line(&chars[..n])),
        _ => line(&chars),
    }
}

fn add_lines(out: &mut String, indent: &str, wait: u64, text: &str) {
    if wait > 0 {
        *out += &format!("{indent}wait {wait}\n");
    }
    text.lines().for_each(|line| *out += &format!("{indent}{line}\n"));
}

/// Folds input that repeats at a similar pace into `repeat` blocks. Items are a wait and the lines after it.
fn fold_repeats(items: Vec<(u64, String)>) -> Vec<(u64, String)> {
    let mut out = Vec::new();
    let mut i = 0;
    // A repeat also waits after its last pass, which comes out of the next wait.
    let mut waited = 0;
    while let Some((wait, text)) = items.get(i) {
        let rest = &items[i..];
        let periods = 1..=MAX_REPEAT_LINES.min(rest.len() / 2);
        let best = periods.rev().filter_map(|n| find_repeat(rest, n)).max_by_key(|r| r.lines_saved);
        let wait = wait.saturating_sub(waited);
        match best {
            Some(repeat) => {
                out.push((wait, repeat.text));
                waited = repeat.last_wait;
                i += repeat.items;
            }
            None => {
                out.push((wait, text.clone()));
                waited = 0;
                i += 1;
            }
        }
    }
    out
}

struct Repeat {
    text: String,
    items: usize,
    last_wait: u64,
    lines_saved: usize,
}

/// Looks for the first `period` items happening again right after, at least enough to save three lines.
fn find_repeat(items: &[(u64, String)], period: usize) -> Option<Repeat> {
    // Per item: its waits added up and counted. The very first wait is outside of the repeat.
    let mut waits: Vec<(u64, u64)> = items[..period].iter().map(|item| (item.0, 1)).collect();
    waits[0] = (0, 0);
    let mut count = 1;
    for pass in items.chunks_exact(period).skip(1) {
        let same = pass.iter().zip(items).zip(&waits).all(|((a, b), &(sum, n))| {
            let average = sum.checked_div(n).unwrap_or(a.0);
            a.1 == b.1 && a.0.abs_diff(average) <= 50 + average / 4
        });
        if !same {
            break;
        }
        waits.iter_mut().zip(pass).for_each(|(w, item)| *w = (w.0 + item.0, w.1 + 1));
        count += 1;
    }
    if count < 2 {
        return None;
    }
    let average = |k: usize| {
        let (sum, n) = waits[k];
        (sum as f64 / n as f64 / 10.0).round() as u64 * 10
    };
    let mut body = String::new();
    for (k, item) in items[..period].iter().enumerate() {
        add_lines(&mut body, "  ", if k == 0 { 0 } else { average(k) }, &item.1);
    }
    let last_wait = average(0);
    add_lines(&mut body, "  ", last_wait, "");
    let mut before = String::new();
    items[..period * count].iter().for_each(|(wait, text)| add_lines(&mut before, "", *wait, text));
    let lines_before = before.lines().count() - usize::from(items[0].0 > 0);
    let text = format!("repeat {count}\n{body}end");
    let lines_saved = lines_before.checked_sub(text.lines().count()).filter(|&saved| saved >= 3)?;
    Some(Repeat { text, items: period * count, last_wait, lines_saved })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::script::parse;

    const ENTER: Key = 0x0D;

    /// Presses keys from a list such as "+h -h", 40 ms apart. Capitals are typed characters.
    fn keys(r: &mut Recorder, start: u64, list: &str) {
        for (i, word) in list.split(' ').enumerate() {
            let (key, typed) = match &word[1..] {
                "shift" => (SHIFT, None),
                "ctrl" => (CTRL, None),
                "enter" => (ENTER, None),
                "left" => (0x125, None),
                c => (c.to_uppercase().as_bytes()[0].into(), if r.holds(&[CTRL]) { None } else { c.chars().next() }),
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

    /// What a key types while others are held, on a layout where it types `text`.
    fn typed(held: &[Key], key: Key, text: &str) -> Option<char> {
        let mut r = Recorder::new(10, false);
        held.iter().for_each(|&key| r.key(0, key, true, None));
        r.typed(key, |_, _| units(text))
    }

    fn units(text: &str) -> (i32, [u16; 8]) {
        let mut units = [0; 8];
        text.encode_utf16().zip(&mut units).for_each(|(unit, to)| *to = unit);
        (text.encode_utf16().count() as i32, units)
    }

    #[test]
    fn shortcuts_type_nothing_but_shift_and_altgr_do() {
        const A: Key = 0x41;
        for held in [&[][..], &[SHIFT], &[RSHIFT], &[CTRL, RALT], &[CTRL, RALT, SHIFT]] {
            assert_eq!(typed(held, A, "a"), Some('a'), "{held:x?}");
        }
        for held in [&[CTRL][..], &[RCTRL], &[ALT], &[RALT], &[CTRL, ALT], &[WIN], &[RWIN], &[WIN, CTRL, RALT]] {
            assert_eq!(typed(held, A, "a"), None, "{held:x?}");
        }
        // No text, a control character, and more than one unit.
        for text in ["", "\u{8}", "ab", "\u{1F600}"] {
            assert_eq!(typed(&[], A, text), None, "{text:?}");
        }
    }

    #[test]
    fn the_layout_hears_about_shift_and_altgr() {
        for (held, expected) in [
            (&[][..], (false, false)),
            (&[SHIFT], (true, false)),
            (&[RSHIFT], (true, false)),
            (&[CTRL, RALT], (false, true)),
        ] {
            let mut r = Recorder::new(10, false);
            held.iter().for_each(|&key| r.key(0, key, true, None));
            let mut asked = None;
            r.typed(0x41, |shift, altgr| {
                asked = Some((shift, altgr));
                units("a")
            });
            assert_eq!(asked, Some(expected), "{held:x?}");
        }
    }

    #[test]
    fn a_dead_key_and_the_letter_after_it_are_real_keys() {
        let mut r = Recorder::new(10, false);
        let mut press = |text| r.typed(0x41, |_, _| units(text));
        assert_eq!(press("a"), Some('a'));
        assert_eq!(r.typed(0xDD, |_, _| (-1, [0; 8])), None);
        let mut press = |text| r.typed(0x41, |_, _| units(text));
        // Shift, which types nothing, may come in between.
        assert_eq!([press(""), press("a"), press("a")], [None, None, Some('a')]);
        // The next recording starts fresh.
        assert_eq!(r.typed(0xDD, |_, _| (-1, [0; 8])), None);
        assert_eq!(typed(&[], 0x41, "a"), Some('a'));
    }

    #[test]
    fn numpad_keys_stay_numpad_keys() {
        for key in [0x60, 0x65, 0x6B, 0x6F | EXT] {
            assert_eq!(typed(&[], key, "5"), None);
        }
        assert_eq!(typed(&[], 0x35, "5"), Some('5'));
    }

    #[test]
    fn typing_hello_five_times_is_short() {
        let mut r = Recorder::new(10, false);
        for i in 0..5 {
            // The last letter overlaps with Enter, as in real fast typing.
            keys(&mut r, i * 1000, "+h +e -h -e +l -l +l -l +o +enter -o -enter");
        }
        assert_eq!(r.finish(false), "repeat 5\n  type hello\n  wait 40\n  press enter\n  wait 620\nend\n");
    }

    /// Presses 2 and 5 in turn, ten times, with an uneven pace.
    fn switch_slots(relative: bool, pace: u64) -> String {
        let mut r = Recorder::new(10, relative);
        let mut t = 0;
        for i in 0..20 {
            let c = if i % 2 == 0 { '2' } else { '5' };
            r.key(t, c as Key, true, Some(c));
            // In games, only short taps become `press`.
            r.key(t + if relative { 40 } else { 60 }, c as Key, false, None);
            t += pace + [0, 20, 40][i % 3];
        }
        r.finish(false)
    }

    #[test]
    fn switching_slots_ten_times_is_one_short_repeat() {
        assert_eq!(switch_slots(false, 200), "repeat 10\n  type 25\nend\n");
        // A game needs time to switch, so there the pace stays.
        let expected = "repeat 10\n  press 2\n  wait 300\n  press 5\n  wait 300\nend\n";
        assert_eq!(switch_slots(true, 300), expected);
    }

    #[test]
    fn games_keep_how_long_keys_are_held() {
        const SPACE: Key = 0x20;
        let mut r = Recorder::new(10, true);
        for (t, key, down, typed) in [
            (0, 0x57, true, Some('w')),
            (250, 0x57, false, None),
            // A short jump in the middle of a step.
            (500, 0x57, true, Some('w')),
            (600, SPACE, true, Some(' ')),
            (640, SPACE, false, None),
            (780, 0x57, false, None),
            // A slot switch while sprinting: a typed quote would not be a key press.
            (1000, SHIFT, true, None),
            (1100, 0x32, true, Some('"')),
            (1140, 0x32, false, None),
            (1200, SHIFT, false, None),
            // Short, but overlapping.
            (1500, 0x57, true, Some('w')),
            (1520, 0x44, true, Some('d')),
            (1540, 0x57, false, None),
            (1560, 0x44, false, None),
        ] {
            r.key(t, key, down, typed);
        }
        r.mouse_button(2000, 0, 0, 1, true);
        r.mouse_button(2200, 0, 0, 1, false);
        let expected = [
            "down w\nwait 250\nup w\nwait 250\ndown w\nwait 100\npress space\nwait 160\nup w\nwait 220",
            "down shift\nwait 100\npress 2\nwait 80\nup shift\nwait 300",
            "down w\nwait 20\ndown d\nwait 20\nup w\nwait 20\nup d\nwait 440",
            "down mouseleft\nwait 200\nup mouseleft\n",
        ];
        assert_eq!(r.finish(false), expected.join("\n"));
    }

    #[test]
    fn single_characters_are_typed_but_a_space_is_pressed() {
        let mut r = Recorder::new(10, false);
        for (t, c) in [(0, '#'), (1000, ' '), (2000, '{')] {
            r.key(t, 0x41, true, Some(c));
            r.key(t + 50, 0x41, false, None);
        }
        assert_eq!(r.finish(false), "type #\nwait 960\npress a\nwait 980\ntype {{\n");
    }

    #[test]
    fn repeats_need_the_same_input_at_a_similar_pace() {
        let items = |waits: &[u64]| waits.iter().map(|&w| (w, "press enter".to_string())).collect::<Vec<_>>();
        let folded = fold_repeats(items(&[70, 100, 120, 80, 100, 3000]));
        assert_eq!(folded.len(), 2);
        assert_eq!(folded[0], (70, "repeat 5\n  press enter\n  wait 100\nend".to_string()));
        // The repeat already waited 100 of these.
        assert_eq!(folded[1].0, 2900);
        assert_eq!(fold_repeats(items(&[0, 100, 1000, 100, 1000])).len(), 5);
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

    fn moves(r: &mut Recorder, list: &[(u64, i32, i32)]) {
        list.iter().for_each(|&(t, x, y)| r.mouse_move(t, x, y));
    }

    /// Presses and releases keys at the given times.
    fn timed(list: &[(u64, Key, bool)]) -> String {
        let mut r = Recorder::new(10, false);
        list.iter().for_each(|&(t, key, down)| r.key(t, key, down, None));
        r.finish(false)
    }

    #[test]
    fn recordings_can_start_at_any_time() {
        let mut r = Recorder::new(10, false);
        moves(&mut r, &[(5000, 0, 0), (5010, 1, 1), (5020, 2, 2)]);
        r.mouse_button(5050, 2, 2, 1, true);
        assert_eq!(r.finish(true), "move 0 0\nwait 20\nmove 2 2\nwait 30\ndown mouseleft\n");
        let mut r = Recorder::new(10, false);
        r.scroll(5000, 1, 1, 120, false);
        r.scroll(5050, 1, 1, 120, false);
        assert_eq!(r.finish(false), "move 1 1\nscroll 2\n");
    }

    #[test]
    fn only_tidy_waits_are_rounded_and_the_rest_carries_over() {
        for (exact, expected) in [
            (false, "down shift\nwait 410\nup shift\nwait 410\ndown shift\nwait 420\nup shift\n"),
            (true, "down shift\nwait 414\nup shift\nwait 414\ndown shift\nwait 414\nup shift\n"),
        ] {
            let mut r = Recorder::new(10, false);
            for i in 0..4 {
                r.key(i * 414, SHIFT, i % 2 == 0, None);
            }
            assert_eq!(r.finish(exact), expected);
        }
    }

    #[test]
    fn scrolling_only_adds_up_in_one_direction() {
        let mut r = Recorder::new(10, false);
        for (t, delta, sideways) in [(0, 120, false), (50, -120, false), (100, -120, true)] {
            r.scroll(t, 1, 1, delta, sideways);
        }
        assert_eq!(r.finish(false), "move 1 1\nscroll 1\nwait 50\nscroll -1\nwait 50\nhscroll -1\n");
    }

    #[test]
    fn a_tap_lasts_at_most_300_ms() {
        assert_eq!(timed(&[(0, ENTER, true), (300, ENTER, false)]), "press enter\n");
        assert_eq!(timed(&[(0, ENTER, true), (301, ENTER, false)]), "down enter\nwait 300\nup enter\n");
        // Repeating while held does something in many programs, so it is no tap.
        assert_eq!(
            timed(&[(0, ENTER, true), (250, ENTER, true), (280, ENTER, false)]),
            "down enter\nwait 250\ndown enter\nwait 30\nup enter\n"
        );
    }

    #[test]
    fn a_shortcut_lasts_at_most_a_second() {
        let ctrl_c = |end| timed(&[(5000, CTRL, true), (5950, 0x43, true), (5990, 0x43, false), (end, CTRL, false)]);
        assert_eq!(ctrl_c(6000), "press ctrl+c\n");
        assert!(ctrl_c(6001).starts_with("down ctrl\n"));
    }

    #[test]
    fn other_input_during_a_shortcut_or_click_is_kept() {
        assert_eq!(
            timed(&[(0, ENTER, true), (400, CTRL, true), (440, ENTER, false), (480, CTRL, false)]),
            "down enter\nwait 400\ndown ctrl\nwait 40\nup enter\nwait 40\nup ctrl\n"
        );
        assert_eq!(
            timed(&[(0, 1, true), (40, ENTER, true), (80, ENTER, false), (120, 1, false)]),
            "down mouseleft\nwait 40\npress enter\nwait 60\nup mouseleft\n"
        );
    }

    #[test]
    fn typing_goes_on_after_a_pause_of_up_to_500_ms() {
        for (pause, expected) in [(500, "type ab\n"), (501, "type a\nwait 460\ntype b\n")] {
            let mut r = Recorder::new(10, false);
            for (t, key, c) in [(0, 0x41, 'a'), (pause, 0x42, 'b')] {
                r.key(t, key, true, Some(c));
                r.key(t + 40, key, false, None);
            }
            assert_eq!(r.finish(false), expected);
        }
    }

    #[test]
    fn shift_can_be_pressed_for_every_capital() {
        assert_eq!(tidy("+shift +H -H -shift +shift +I -I -shift"), "type HI\n");
    }

    #[test]
    fn a_row_of_the_same_character_is_not_a_repeat() {
        assert_eq!(type_line("aaaaaaaa"), "type aaaaaaaa");
        assert_eq!(type_line("abababab"), "repeat 4\n  type ab\nend");
    }

    #[test]
    fn a_diagonal_path_is_one_glide() {
        let mut r = Recorder::new(100, false);
        for i in 0..=20 {
            r.mouse_move(i * 10, 100 + i as i32 * 5, 100 + i as i32 * 10);
        }
        assert_eq!(r.finish(false), "move 100 100\nmove 200 300 200\n");
    }

    #[test]
    fn a_glide_covers_at_most_100_moves() {
        let mut r = Recorder::new(100, false);
        for i in 0..=250 {
            r.mouse_move(i * 10, i as i32, 0);
        }
        assert_eq!(r.finish(false), "move 0 0\nmove 100 0 1000\nmove 200 0 1000\nmove 250 0 500\n");
    }

    #[test]
    fn a_pause_of_more_than_100_ms_splits_a_path() {
        let path = |list: &[(u64, i32, i32)]| {
            let mut r = Recorder::new(100, false);
            moves(&mut r, list);
            r.finish(false)
        };
        assert_eq!(path(&[(0, 0, 0), (100, 1, 0), (200, 2, 0)]), "move 0 0\nmove 2 0 200\n");
        assert_eq!(
            path(&[(0, 0, 0), (50, 1, 0), (100, 2, 0), (250, 5, 0), (300, 6, 0)]),
            "move 0 0\nmove 2 0 100\nwait 150\nmove 5 0\nmove 6 0 50\n"
        );
    }

    #[test]
    fn moves_at_the_same_time_are_jumps() {
        let mut r = Recorder::new(10, false);
        r.mouse_move(0, 0, 0);
        r.mouse_button(0, 5, 5, 1, true);
        r.mouse_button(40, 5, 5, 1, false);
        assert_eq!(r.finish(false), "move 0 0\nmove 5 5\npress mouseleft\n");
    }

    #[test]
    fn a_repeat_has_to_save_three_lines() {
        let items = |waits: &[u64]| waits.iter().map(|&w| (w, "press enter".to_string())).collect::<Vec<_>>();
        assert_eq!(fold_repeats(items(&[0; 6])), [(0, "repeat 6\n  press enter\nend".to_string())]);
        // The wait before the first press stays outside, so folding does not save that line.
        assert_eq!(fold_repeats(items(&[70, 0, 0, 0, 0])).len(), 5);
        // Longer waits may differ more.
        let folded = fold_repeats(items(&[0, 400, 520, 400, 520]));
        assert_eq!(folded, [(0, "repeat 5\n  press enter\n  wait 460\nend".to_string())]);
    }

    #[test]
    fn two_passes_are_enough_for_a_repeat() {
        let keys = ["a", "b", "c", "d", "e"];
        let items: Vec<_> = keys.iter().chain(&keys).map(|key| (0, format!("press {key}"))).collect();
        let body: String = keys.iter().map(|key| format!("  press {key}\n")).collect();
        assert_eq!(fold_repeats(items), [(0, format!("repeat 2\n{body}end"))]);
    }
}
