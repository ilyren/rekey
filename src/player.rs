//! Runs a parsed script. Knows nothing about Windows, so it can be tested anywhere.

use crate::expr::{Context, Expr, Value, Vars, call_built_in};
use crate::keys::{Key, SHIFT, is_modifier};
use crate::script::{Block, Cmd, Parser, Script, parse_press};
use std::collections::{HashSet, VecDeque};
use std::io::BufRead;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

#[derive(Debug, PartialEq)]
pub enum Action<'a> {
    Key(Key, bool),
    Move(i32, i32),
    MoveBy(i32, i32),
    /// Wheel delta, 120 per notch.
    Scroll(i32),
    HScroll(i32),
    /// Text as real key presses without any waiting, as far as the keyboard has them.
    Type(&'a str),
    /// Text as plain characters.
    Paste(&'a str),
}

/// What the player needs from the computer it runs on.
pub trait System {
    fn send(&mut self, action: Action) -> Result<(), String>;
    fn cursor(&self) -> (i32, i32);
    /// The key that types this character, and whether it needs Shift.
    fn key_for(&self, c: char) -> Option<(Key, bool)>;
    /// Whether the user holds this key. Keys that scripts press don't count.
    fn is_held(&self, key: Key) -> bool;
    fn now(&self) -> Instant;
    fn sleep(&mut self, time: Duration);
}

/// Things that happen while a script runs.
pub enum Event {
    /// Run the hotkey with this index.
    Hotkey(usize),
    /// Run these commands, sent by another program.
    Input(Block),
    Error(String),
}

/// Passes on commands from another program until the input ends. Blocks are sent once they are complete.
pub fn read_input(input: impl BufRead, events: Sender<Event>) {
    let mut parser = Parser::default();
    for line in input.lines() {
        let block = line.map_err(|e| e.to_string()).and_then(|line| {
            parser.feed(&line)?;
            parser.take_ready()
        });
        let event = match block {
            Ok(None) => continue,
            Ok(Some(block)) => Event::Input(block),
            Err(e) => Event::Error(format!("Input line {}: {e}", parser.line)),
        };
        let failed = matches!(event, Event::Error(_));
        // Sending fails when the script has ended, so nobody is listening.
        if events.send(event).is_err() || failed {
            return;
        }
    }
    if let Err(e) = parser.finish() {
        _ = events.send(Event::Error(format!("Input: {e}")));
    }
}

/// Why a block ended before its last command.
#[derive(PartialEq)]
enum Exit {
    Break,
    Return(Value),
}

/// How long `press` and `type` hold a key. Games that poll input miss zero-length presses.
pub const HOLD_MS: f64 = 20.0;
/// Pause after each typed key, so games see a double letter as two presses.
pub const GAP_MS: f64 = 20.0;
/// How often waits look for events and for the stop key.
const POLL: Duration = Duration::from_millis(10);
/// An unassigned key. Pressed before Alt or Win goes up, it keeps menus from opening.
const MASK_KEY: Key = 0xE8;

/// Lateness up to this is made up for by shortening the next waits.
const MAX_CATCH_UP: Duration = Duration::from_millis(50);
/// Waits never get shorter than this to make up for lateness. Shorter ones are mostly taps and pauses in games.
const SHORT_WAIT_MS: f64 = 100.0;
/// Shortest pass of an endless loop, so an empty one can't eat a whole CPU core.
const MIN_PASS: Duration = Duration::from_millis(1);

/// Functions deeper than this are most likely calling themselves without end.
const MAX_CALLS: usize = 100;
/// Stack for the thread that plays, enough for that many calls inside the deepest calculations. Only what is used of it
/// takes memory.
pub const STACK_SIZE: usize = 256 << 20;

/// Time between the steps of a glide.
const GLIDE_STEP_MS: f64 = 8.0;

pub struct Player<'a> {
    script: &'a Script,
    events: &'a Receiver<Event>,
    /// Hotkeys that are running. Pressing one again does nothing until it is done.
    running: HashSet<usize>,
    /// Modifiers that hotkeys let go of, to press again after the last hotkey if the user still holds them.
    released: Vec<Key>,
    /// Commands from another program, waiting for the ones before them to finish.
    inputs: VecDeque<Block>,
    running_input: bool,
    stop: &'a AtomicBool,
    system: &'a mut dyn System,
    /// When the next command is due. Waits add to this, so timing errors don't build up.
    due: Instant,
    held: Vec<Key>,
    /// Milliseconds, see `HOLD_MS` and `GAP_MS`.
    hold: f64,
    gap: f64,
    vars: Vars,
    /// The parameters and loop variables of each running function or hotkey.
    frames: Vec<Vars>,
    /// The stop key ended a function in the middle of a command.
    aborted: bool,
    /// The line being run, for error messages.
    line: usize,
}

impl<'a> Player<'a> {
    /// Keeps running after the main part for as long as `events` has a sender.
    pub fn new(
        script: &'a Script,
        events: &'a Receiver<Event>,
        stop: &'a AtomicBool,
        system: &'a mut dyn System,
    ) -> Self {
        Player {
            script,
            events,
            running: HashSet::new(),
            released: Vec::new(),
            inputs: VecDeque::new(),
            running_input: false,
            stop,
            due: system.now(),
            system,
            held: Vec::new(),
            hold: HOLD_MS,
            gap: GAP_MS,
            vars: Vars::new(),
            frames: Vec::new(),
            aborted: false,
            line: 0,
        }
    }

    pub fn play(&mut self) -> Result<(), String> {
        let result = match self.run(&self.script.main).and_then(|_| self.listen()) {
            Err(_) if self.aborted => Ok(()),
            Err(e) if self.line > 0 => Err(format!("Line {}: {e}", self.line)),
            result => result,
        };
        // Never leave keys stuck down, even if the script was stopped halfway.
        let held = std::mem::take(&mut self.held);
        // `and` keeps the first error, and a key that fails doesn't keep the others down.
        held.iter().rev().fold(result, |result, &key| result.and(self.system.send(Action::Key(key, false))))
    }

    fn listen(&mut self) -> Result<(), String> {
        while !self.stopped() {
            match self.events.recv_timeout(Duration::from_millis(100)) {
                Ok(event) => self.handle(event)?,
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }
        Ok(())
    }

    /// Called in waits and between loop passes, so hotkeys can interrupt those and nothing else.
    fn handle_events(&mut self) -> Result<(), String> {
        while let Ok(event) = self.events.try_recv() {
            self.handle(event)?;
        }
        Ok(())
    }

    fn handle(&mut self, event: Event) -> Result<(), String> {
        match event {
            Event::Error(e) => {
                // Not caused by a line of the script.
                self.line = 0;
                Err(e)
            }
            Event::Hotkey(i) if self.running.insert(i) => {
                let script = self.script;
                let hotkey = &script.hotkeys[i];
                let result = self.release_modifiers(&hotkey.keys).and_then(|_| self.interrupt(&hotkey.body));
                self.running.remove(&i);
                let restored = if self.running.is_empty() { self.restore_modifiers() } else { Ok(()) };
                result.and(restored)
            }
            Event::Hotkey(_) => Ok(()),
            Event::Input(block) => {
                self.inputs.push_back(block);
                if self.running_input {
                    return Ok(());
                }
                self.running_input = true;
                while let Some(block) = self.inputs.pop_front() {
                    self.interrupt(&block).map_err(|e| format!("(of the input) {e}"))?;
                }
                self.running_input = false;
                Ok(())
            }
        }
    }

    /// The user still holds the hotkey's modifiers, which would change what the script types.
    fn release_modifiers(&mut self, keys: &[Key]) -> Result<(), String> {
        let modifiers: Vec<Key> = keys[..keys.len() - 1].iter().copied().filter(|&k| is_modifier(k)).collect();
        if !modifiers.is_empty() {
            self.press_mask()?;
        }
        for key in modifiers {
            self.system.send(Action::Key(key, false))?;
            if !self.released.contains(&key) {
                self.released.push(key);
            }
        }
        Ok(())
    }

    fn restore_modifiers(&mut self) -> Result<(), String> {
        for key in std::mem::take(&mut self.released) {
            if !self.user_holds(key) {
                continue;
            }
            self.system.send(Action::Key(key, true))?;
            self.press_mask()?;
            // Let go in the meantime: the real release may have come before our press.
            if !self.user_holds(key) {
                self.system.send(Action::Key(key, false))?;
            }
        }
        Ok(())
    }

    /// Whether the user holds this key, or one that is remapped to it.
    fn user_holds(&self, key: Key) -> bool {
        let remaps = &self.script.remaps;
        remaps.iter().any(|&(from, to)| to == key && self.system.is_held(from))
            || self.system.is_held(key) && remaps.iter().all(|&(from, _)| from != key)
    }

    fn press_mask(&mut self) -> Result<(), String> {
        self.system.send(Action::Key(MASK_KEY, true))?;
        self.system.send(Action::Key(MASK_KEY, false))
    }

    fn interrupt(&mut self, block: &[(usize, Cmd)]) -> Result<(), String> {
        let line = self.line;
        self.due = self.system.now();
        self.frames.push(Vars::new());
        self.run(block)?;
        self.frames.pop();
        self.due = self.system.now();
        self.line = line;
        Ok(())
    }

    /// Parameters and loop variables belong to their function. All other variables are shared.
    fn set(&mut self, name: &str, value: Value) {
        match self.frames.last_mut().and_then(|frame| frame.get_mut(name)) {
            Some(param) => *param = value,
            None => _ = self.vars.insert(name.into(), value),
        }
    }

    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    fn run(&mut self, block: &[(usize, Cmd)]) -> Result<Option<Exit>, String> {
        for (line, cmd) in block {
            if self.stopped() {
                break;
            }
            self.line = *line;
            let mut exit = None;
            match cmd {
                Cmd::Set(name, value) => {
                    let value = value.eval(self)?;
                    self.set(name, value);
                }
                Cmd::Move(x, y, ms) => self.glide(x, y, ms.as_ref(), false)?,
                Cmd::MoveBy(x, y, ms) => self.glide(x, y, ms.as_ref(), true)?,
                Cmd::Down(key) => self.key(*key, true)?,
                Cmd::Up(key) => self.key(*key, false)?,
                Cmd::Press(keys, hold) => {
                    let hold = self.ms_or(hold.as_ref(), self.hold)?;
                    self.press(keys, hold)?;
                }
                Cmd::PressNamed(names, hold) => {
                    let hold = self.ms_or(hold.as_ref(), self.hold)?;
                    let names = names.eval(self)?.to_string();
                    self.press(&parse_press(&names)?, hold)?;
                }
                Cmd::Scroll(notches) => {
                    let delta = self.num(notches)? * 120.0;
                    self.system.send(Action::Scroll(delta.round() as i32))?;
                }
                Cmd::HScroll(notches) => {
                    let delta = self.num(notches)? * 120.0;
                    self.system.send(Action::HScroll(delta.round() as i32))?;
                }
                Cmd::Type(text, hold, gap) => {
                    let text = text.eval(self)?.to_string();
                    let hold = self.ms_or(hold.as_ref(), self.hold)?;
                    let gap = self.ms_or(gap.as_ref(), self.gap)?;
                    self.type_text(&text, hold, gap)?;
                }
                Cmd::Timing(hold, gap) => (self.hold, self.gap) = (self.ms(hold)?, self.ms(gap)?),
                Cmd::Paste(text) => {
                    let text = text.eval(self)?.to_string();
                    self.system.send(Action::Paste(&text))?;
                }
                Cmd::Wait(ms) => {
                    let ms = self.ms(ms)?;
                    self.sleep(ms, ms.min(SHORT_WAIT_MS), true)?;
                }
                Cmd::Repeat(None, body) => {
                    while !self.stopped() && exit.is_none() {
                        exit = self.endless_pass(body)?;
                    }
                }
                Cmd::While(condition, body) => {
                    while !self.stopped() && exit.is_none() && condition.eval(self)?.is_true() {
                        exit = self.endless_pass(body)?;
                        self.line = *line;
                    }
                }
                Cmd::For(name, range, body) => {
                    let (mut i, last) = range.range(self)?;
                    while i <= last && !self.stopped() && exit.is_none() {
                        // Local to a function or hotkey, which may run inside a loop with the same variable.
                        self.frames.last_mut().unwrap_or(&mut self.vars).insert(name.clone(), Value::Num(i));
                        exit = self.pass(body)?;
                        i += 1.0;
                    }
                }
                Cmd::If(branches) => {
                    for (condition, body) in branches {
                        if condition.eval(self)?.is_true() {
                            exit = self.run(body)?;
                            break;
                        }
                    }
                }
                Cmd::Repeat(Some(count), body) => {
                    let count = self.num(count)? as u64;
                    for _ in 0..count {
                        if self.stopped() || exit.is_some() {
                            break;
                        }
                        exit = self.pass(body)?;
                    }
                }
                Cmd::Break => return Ok(Some(Exit::Break)),
                Cmd::Return(value) => return Ok(Some(Exit::Return(value.eval(self)?))),
                Cmd::Call(call) => _ = call.eval(self)?,
            }
            if exit == Some(Exit::Break) && !matches!(cmd, Cmd::If(_)) {
                // It was for this loop.
                exit = None;
            }
            if exit.is_some() {
                return Ok(exit);
            }
        }
        Ok(None)
    }

    fn num(&mut self, expr: &Expr) -> Result<f64, String> {
        expr.eval(self)?.num()
    }

    fn ms(&mut self, expr: &Expr) -> Result<f64, String> {
        let mut gaussian = false;
        expr.visit(&mut |e| gaussian |= matches!(e, Expr::Call(name, _) if name == "gaussian"));
        match self.num(expr)? {
            // Now and then it lands far below its mean, which must not stop the script.
            ms if ms < 0.0 && gaussian => Ok(0.0),
            ms if ms < 0.0 => Err(format!("can't wait {ms} ms")),
            ms => Ok(ms),
        }
    }

    fn ms_or(&mut self, ms: Option<&Expr>, usual: f64) -> Result<f64, String> {
        ms.map_or(Ok(usual), |ms| self.ms(ms))
    }

    fn glide(&mut self, x: &Expr, y: &Expr, ms: Option<&Expr>, relative: bool) -> Result<(), String> {
        let (x, y) = (self.num(x)?, self.num(y)?);
        let ms = self.ms_or(ms, 0.0)?;
        let (x0, y0) = if relative || ms == 0.0 { (0, 0) } else { self.system.cursor() };
        let steps = (ms / GLIDE_STEP_MS).ceil().max(1.0) as u64;
        let mut last = (0, 0);
        for step in 1..=steps {
            if ms > 0.0 {
                self.sleep(ms / steps as f64, 0.0, true)?;
            }
            if self.stopped() {
                break;
            }
            let part = step as f64 / steps as f64;
            let between = |from: i32, to: f64| (f64::from(from) + (to - f64::from(from)) * part).round() as i32;
            let at = (between(x0, x), between(y0, y));
            self.system.send(if relative {
                Action::MoveBy(at.0 - last.0, at.1 - last.1)
            } else {
                Action::Move(at.0, at.1)
            })?;
            last = at;
        }
        Ok(())
    }

    fn pass(&mut self, body: &[(usize, Cmd)]) -> Result<Option<Exit>, String> {
        self.handle_events()?;
        self.run(body)
    }

    fn endless_pass(&mut self, body: &[(usize, Cmd)]) -> Result<Option<Exit>, String> {
        let start = self.system.now();
        let exit = self.pass(body)?;
        if self.system.now() - start < MIN_PASS {
            self.system.sleep(MIN_PASS);
            self.due = self.system.now();
        }
        Ok(exit)
    }

    fn press(&mut self, keys: &[Key], hold: f64) -> Result<(), String> {
        keys.iter().try_for_each(|&key| self.key(key, true))?;
        // No events here: a hotkey must not type while these keys are down.
        self.sleep(hold, hold, false)?;
        keys.iter().rev().try_for_each(|&key| self.key(key, false))
    }

    fn type_text(&mut self, text: &str, hold: f64, gap: f64) -> Result<(), String> {
        // Real keys would turn into shortcuts, and pressing Shift would release a held one.
        if self.held.iter().any(|&key| is_modifier(key)) {
            return self.system.send(Action::Paste(text));
        }
        if hold == 0.0 && gap == 0.0 {
            return self.system.send(Action::Type(text));
        }
        // Characters without a key can't be held, so they go out together.
        let mut no_key = String::new();
        for c in text.chars() {
            if self.stopped() {
                return Ok(());
            }
            let Some((key, shift)) = self.system.key_for(c) else {
                no_key.push(c);
                continue;
            };
            if !no_key.is_empty() {
                self.system.send(Action::Paste(&std::mem::take(&mut no_key)))?;
            }
            let keys = [SHIFT, key];
            self.press(if shift { &keys } else { &keys[1..] }, hold)?;
            self.sleep(gap, gap, false)?;
        }
        if no_key.is_empty() { Ok(()) } else { self.system.send(Action::Paste(&no_key)) }
    }

    fn key(&mut self, key: Key, down: bool) -> Result<(), String> {
        self.system.send(Action::Key(key, down))?;
        self.held.retain(|&k| k != key);
        if down {
            self.held.push(key);
        }
        Ok(())
    }

    /// Makes up for lateness, but lasts at least `min` ms.
    fn sleep(&mut self, ms: f64, min: f64, interruptible: bool) -> Result<(), String> {
        let now = self.system.now();
        if now > self.due + MAX_CATCH_UP {
            self.due = now;
        }
        // Longer than 49 days is as good as forever, and can't overflow.
        let duration = |ms: f64| Duration::from_secs_f64(ms.min(u32::MAX.into()) / 1000.0);
        self.due += duration(ms);
        let due = self.due;
        // Games miss keys and pauses that are too brief.
        let end = due.max(now + duration(min));
        while !self.stopped() {
            if interruptible {
                self.handle_events()?;
            }
            let left = end.saturating_duration_since(self.system.now());
            if left.is_zero() {
                break;
            }
            self.system.sleep(left.min(POLL));
        }
        self.due = due;
        Ok(())
    }
}

impl Context for Player<'_> {
    fn var(&self, name: &str) -> Option<Value> {
        self.frames.last().and_then(|frame| frame.get(name)).or_else(|| self.vars.get(name)).cloned()
    }

    fn call(&mut self, name: &str, args: Vec<Value>) -> Result<Value, String> {
        let script = self.script;
        // Calls in the script were checked when it was loaded, but input can call anything.
        let Some(function) = script.function(name, args.len())? else {
            return Ok(Value::Num(call_built_in(name, args[0].num()?, args[1].num()?)));
        };
        if self.frames.len() >= MAX_CALLS {
            return Err(format!("'{name}' is called too deep. Does it call itself without end?"));
        }
        let line = self.line;
        self.frames.push(function.params.iter().cloned().zip(args).collect());
        let exit = self.run(&function.body)?;
        self.frames.pop();
        if self.stopped() {
            // The command that needs the result must not run without it.
            self.aborted = true;
            return Err("stopped".into());
        }
        self.line = line;
        Ok(match exit {
            Some(Exit::Return(value)) => value,
            _ => Value::Num(0.0),
        })
    }

    fn is_held(&self, key: Key) -> bool {
        self.system.is_held(key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::script::parse;
    use std::cell::Cell;
    use std::sync::mpsc::channel;

    /// Time that passes only when a test or the player says so.
    struct Clock {
        start: Instant,
        ms: Cell<f64>,
    }

    impl Clock {
        fn new() -> Self {
            Clock { start: Instant::now(), ms: Cell::new(0.0) }
        }

        fn pass(&self, ms: f64) {
            self.ms.set(self.ms.get() + ms);
        }
    }

    /// Calls a function for every action. Has keys for digits and "!" only.
    struct Fake<'a, F>(&'a Clock, F);

    impl<F: FnMut(Action) -> Result<(), String>> System for Fake<'_, F> {
        fn send(&mut self, action: Action) -> Result<(), String> {
            self.1(action)
        }

        fn now(&self) -> Instant {
            self.0.start + Duration::from_secs_f64(self.0.ms.get() / 1000.0)
        }

        fn sleep(&mut self, time: Duration) {
            self.0.pass(time.as_secs_f64() * 1000.0);
        }

        fn cursor(&self) -> (i32, i32) {
            (100, 0)
        }

        fn key_for(&self, c: char) -> Option<(Key, bool)> {
            match c {
                '0'..='9' => Some((c as Key, false)),
                '!' => Some((0x31, true)),
                _ => None,
            }
        }

        fn is_held(&self, key: Key) -> bool {
            // 5, left Shift and Caps Lock.
            matches!(key, 0x35 | 0xA0 | 0x14)
        }
    }

    fn no_events() -> Receiver<Event> {
        channel().1
    }

    /// Runs a script and lists what it sent.
    fn play(text: &str) -> Vec<String> {
        try_play(text).unwrap()
    }

    fn try_play(text: &str) -> Result<Vec<String>, String> {
        play_with(text, vec![])
    }

    /// The events all arrive before the script starts.
    fn play_with(text: &str, events: Vec<Event>) -> Result<Vec<String>, String> {
        let (sender, receiver) = channel();
        events.into_iter().for_each(|e| sender.send(e).unwrap());
        drop(sender);
        let mut sent = Vec::new();
        let clock = Clock::new();
        let mut system = Fake(&clock, |action: Action| {
            sent.push(format!("{action:?}"));
            Ok(())
        });
        Player::new(&parse(text)?, &receiver, &AtomicBool::new(false), &mut system).play()?;
        Ok(sent)
    }

    /// Plays without any events. `send` gets every action.
    fn play_on(
        clock: &Clock,
        text: &str,
        stop: &AtomicBool,
        send: impl FnMut(Action) -> Result<(), String>,
    ) -> Result<(), String> {
        Player::new(&parse(text).unwrap(), &no_events(), stop, &mut Fake(clock, send)).play()
    }

    /// Keys that are still down after a script whose `fail`th action fails, or that is stopped by it.
    fn left_down(text: &str, fail: Option<usize>, stop_at: Option<usize>) -> (Vec<Key>, Result<(), String>) {
        let (stop, mut down, mut count) = (AtomicBool::new(false), Vec::new(), 0);
        let result = play_on(&Clock::new(), text, &stop, |action| {
            count += 1;
            stop.fetch_or(stop_at == Some(count), Ordering::Relaxed);
            if fail == Some(count) {
                return Err(format!("blocked {action:?}"));
            }
            match action {
                Action::Key(key, true) => down.push(key),
                Action::Key(key, false) => down.retain(|&k| k != key),
                _ => {}
            }
            Ok(())
        });
        (down, result)
    }

    #[test]
    fn deep_calls_with_deep_calculations_fit_the_stack() {
        // Every operator level inside every pair of parentheses.
        let deep = format!("{}f(){}", "0 or 1 and 1 == 1 + 1 * (".repeat(48), ")".repeat(48));
        let text = format!("function f()\nx = {deep}\nend\nf()");
        let player = std::thread::Builder::new().stack_size(STACK_SIZE).spawn(move || try_play(&text)).unwrap();
        let error = "Line 2: 'f' is called too deep. Does it call itself without end?";
        assert_eq!(player.join().unwrap(), Err(error.into()));
    }

    #[test]
    fn releases_held_keys_after_an_error() {
        let error = "Line 3: unknown variable 'y'";
        assert_eq!(left_down("down shift\ndown a\nwait y", None, None), (vec![], Err(error.into())));
        // The fourth action is the "up" of ctrl+c.
        let (down, result) = left_down("down shift\npress ctrl+c", Some(4), None);
        assert_eq!((down, result), (vec![], Err("Line 2: blocked Key(67, false)".into())));
    }

    #[test]
    fn releases_held_keys_when_stopped() {
        for text in ["down shift\ndown a\nrepeat\nend", "down shift\npress(5000) a", "down shift\ndown a\nwait 5000"] {
            assert_eq!(left_down(text, None, Some(2)), (vec![], Ok(())), "{text}");
        }
    }

    #[test]
    fn a_key_that_can_not_be_released_does_not_keep_others_down() {
        // The third action releases A, the last key that went down.
        let (down, result) = left_down("down shift\ndown a", Some(3), None);
        assert_eq!((down, result), (vec![0x41], Err("blocked Key(65, false)".into())));
    }

    #[test]
    fn scripts_can_not_press_the_stop_key() {
        assert_eq!(
            try_play("x = 10\npress shift+f{x}"),
            Err("Line 2: f10 stops scripts, so they can't press it. --stop-key f8 chooses another key".into())
        );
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
        let text =
            "# demo\r\n\r\n  MOVE -10 20 # comment\r\npress ctrl+c\r\nscroll -0.5\r\nhscroll 1\r\ntype hi  # {{x} \r\n";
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
                "Paste(\"hi  # {x} \")",
            ]
        );
    }

    #[test]
    fn type_uses_real_keys_unless_they_would_become_shortcuts() {
        let one = ["Key(160, true)", "Key(49, true)", "Key(49, false)", "Key(160, false)"];
        assert_eq!(play("type 2é!"), [&["Key(50, true)", "Key(50, false)", "Paste(\"é\")"], &one[..]].concat());
        assert_eq!(play("type(0 0) 2a"), ["Type(\"2a\")"]);
        assert_eq!(play("paste 2a #{1 + 1}!"), ["Paste(\"2a #2!\")"]);
        assert_eq!(play("down shift\ntype 2"), ["Key(160, true)", "Paste(\"2\")", "Key(160, false)"]);
    }

    #[test]
    fn hold_and_gap_can_be_changed() {
        // Three digits take three holds and three gaps.
        for (text, ms) in [
            ("type 222", 120),
            ("type(5 10) 222", 45),
            ("type(5, 10) 222", 45),
            ("type(30) 222", 150),
            ("timing 10 0\ntype 222\npress a", 40),
            ("timing 10 0\ntype(20 (10 + 10)) 222", 120),
            ("x = 70\npress(x) ctrl+c", 70),
            ("press(60) {2}", 60),
            ("press(60, 15) a", 75),
            ("press(60 15) {2}", 75),
            ("press(random(7, 7), gaussian(25, 0)) a", 32),
        ] {
            assert_eq!(time(text, 0), ms, "{text}");
        }
        assert_eq!(try_play("type(-1) 2"), Err("Line 1: can't wait -1 ms".into()));
        // With a space before it, it is just text.
        assert_eq!(play("timing 0 0\ntype (1 2) a"), ["Type(\"(1 2) a\")"]);
    }

    #[test]
    fn times_can_be_random() {
        for _ in 0..200 {
            assert!((25..=35).contains(&time("press(random(10, 5), random(20, 25)) a", 0)));
        }
        // Half of these are below 0, which counts as 0.
        assert!(try_play("repeat 200\npress(gaussian(0, 5), gaussian(0, 5)) a\nend").is_ok());
        assert_eq!(play("move random(1, 2) 0\nfunction random(a, b)\nreturn 7\nend"), ["Move(7, 0)"]);
    }

    #[test]
    fn press_takes_values() {
        assert_eq!(play("x = 2\npress {x}"), ["Key(50, true)", "Key(50, false)"]);
        assert_eq!(play("k = \"c\"\npress ctrl+{k}")[1], "Key(67, true)");
        assert_eq!(try_play("x = 0.5\npress {x}"), Err("Line 2: unknown key '0.5'".into()));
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
        let text =
            "x=5 # five\nname = \"a # b\" # note\nrepeat 2\nx = x * 2\nend\nmove (x + 1) -x\ntype {name}: twenty";
        assert_eq!(play(text), ["Move(21, -20)", "Paste(\"a # b: twenty\")"]);
    }

    #[test]
    fn if_picks_the_first_true_branch() {
        let text = "for i in 1..4\nif i == 1\ntype one\nelse if i in 2..3\ntype some\nelse\ntype many\nend\nend";
        assert_eq!(play(text), ["Paste(\"one\")", "Paste(\"some\")", "Paste(\"some\")", "Paste(\"many\")"]);
        assert!(play("if 0\ntype a\nend").is_empty());
    }

    #[test]
    fn while_runs_until_its_condition_fails() {
        assert_eq!(play("x = 0\nwhile x < 2\nx = x + 1\nend\nmove x x"), ["Move(2, 2)"]);
        assert_eq!(try_play("x = 1\nwhile x < y\nend"), Err("Line 2: unknown variable 'y'".into()));
    }

    #[test]
    fn break_leaves_only_the_innermost_loop() {
        let text = "for i in 1..2\nrepeat\nif i > 0\nbreak\nend\ntype never\nend\nmove i 0\nend";
        assert_eq!(play(text), ["Move(1, 0)", "Move(2, 0)"]);
        for start in ["repeat 3", "while true", "for i in 1..3"] {
            assert_eq!(play(&format!("{start}\ntype a\nbreak\nend\ntype b")), ["Paste(\"a\")", "Paste(\"b\")"]);
        }
    }

    #[test]
    fn functions_take_values_and_return_one() {
        let text = "move add(1, add(2, 3)) nothing()\n\
            function add(a, b)\nrepeat\nif true\nreturn a + b\nend\nend\nend\n\
            function nothing()\nend";
        assert_eq!(play(text), ["Move(6, 0)"]);
        assert_eq!(play("function f(n)\nif n > 0\nf(n - 1)\nmove n 0\nend\nend\nf(2)"), ["Move(1, 0)", "Move(2, 0)"]);
        assert_eq!(play_input("function f(n)\nmove n 0\nend", "f(3)").unwrap(), ["Move(3, 0)"]);
    }

    #[test]
    fn only_parameters_are_local() {
        let text = "a = 1\nb = 1\nfunction f(a)\na = 5\nb = 5\nend\nf(2)\nmove a b";
        assert_eq!(play(text), ["Move(1, 5)"]);
        // A hotkey that interrupts a function does not see its parameters.
        let text = "on f6\nmove a 0\nend\na = 1\nfunction f(a)\nwait 1\nmove a 0\nend\nf(2)";
        assert_eq!(play_with(text, vec![Event::Hotkey(0)]).unwrap(), ["Move(1, 0)", "Move(2, 0)"]);
    }

    #[test]
    fn loop_variables_stay_in_their_function_or_hotkey() {
        let text = "for i in 1..3\nf()\nmove i 0\nend\nfunction f()\nfor i in 1..5\nend\nend";
        assert_eq!(play(text), ["Move(1, 0)", "Move(2, 0)", "Move(3, 0)"]);
        let text = "on x\nfor i in 1..5\nend\nend\nfor i in 1..2\nwait 1\nmove i 0\nend";
        assert_eq!(play_with(text, vec![Event::Hotkey(0)]).unwrap(), ["Move(1, 0)", "Move(2, 0)"]);
    }

    #[test]
    fn bad_calls_are_explained() {
        for (text, error) in [
            ("f()", "Line 1: unknown function 'f'"),
            ("function f(a)\nend\nf()", "Line 3: 'f' takes 1 value(s), but got 0"),
            ("function f()\nend\nwait f() - 1", "Line 3: can't wait -1 ms"),
            (
                "function f()\nrepeat 1\nif 1\nrepeat 1\nif 1\nx = 1 + f()\nend\nend\nend\nend\nend\nf()",
                "Line 6: 'f' is called too deep. Does it call itself without end?",
            ),
        ] {
            let player = std::thread::Builder::new().stack_size(STACK_SIZE).spawn(move || try_play(text)).unwrap();
            assert_eq!(player.join().unwrap(), Err(error.into()));
        }
    }

    #[test]
    fn stopping_inside_a_function_is_not_an_error() {
        let stop = AtomicBool::new(false);
        let mut sent = 0;
        let text = "function f()\ntype a\nreturn 1\nend\nmove (1 / f()) 0";
        let result = play_on(&Clock::new(), text, &stop, |_| {
            sent += 1;
            stop.store(true, Ordering::Relaxed);
            Ok(())
        });
        assert_eq!(result, Ok(()));
        assert_eq!(sent, 1);
    }

    #[test]
    fn hotkeys_run_during_waits_and_change_variables() {
        let text = "on f6\nx = 5\ntype hotkey\nend\nx = 1\nmove x x\nwait 1\nmove x x";
        assert_eq!(play_with(text, vec![Event::Hotkey(0)]).unwrap(), ["Move(1, 1)", "Paste(\"hotkey\")", "Move(5, 5)"]);
    }

    #[test]
    fn a_hotkey_does_not_interrupt_itself_and_releases_its_modifiers() {
        let text = "on ctrl+x\ntype a\nwait 1\ntype b\nend";
        assert_eq!(
            play_with(text, vec![Event::Hotkey(0), Event::Hotkey(0)]).unwrap(),
            ["Key(232, true)", "Key(232, false)", "Key(162, false)", "Paste(\"a\")", "Paste(\"b\")"]
        );
    }

    #[test]
    fn modifiers_that_are_still_held_come_back_after_the_last_hotkey() {
        let text = "on shift+x\ntype a\nwait 1\ntype b\nend\non shift+y\ntype c\nend";
        let mask = ["Key(232, true)", "Key(232, false)"];
        let expected = [
            &mask[..],
            &["Key(160, false)", "Paste(\"a\")"],
            &mask,
            &["Key(160, false)", "Paste(\"c\")", "Paste(\"b\")", "Key(160, true)"],
            &mask,
        ];
        assert_eq!(play_with(text, vec![Event::Hotkey(0), Event::Hotkey(1)]).unwrap(), expected.concat());

        // Caps Lock acts as Ctrl here.
        let sent = play_with("remap capslock ctrl\non ctrl+x\nend", vec![Event::Hotkey(0)]).unwrap();
        assert_eq!(sent[2..4], ["Key(162, false)", "Key(162, true)"]);
        // Remaps of other keys change nothing.
        let sent = play_with("remap a b\non shift+x\nend", vec![Event::Hotkey(0)]).unwrap();
        assert_eq!(sent[2..4], ["Key(160, false)", "Key(160, true)"]);
    }

    #[test]
    fn modifiers_the_user_let_go_of_stay_up() {
        // Nobody holds Ctrl or F1. Only the keys before the last one were let through, so only those are released.
        for text in ["on ctrl+x\nend", "remap f1 ctrl\non ctrl+x\nend", "on ctrl+shift\nend"] {
            let sent = play_with(text, vec![Event::Hotkey(0)]).unwrap();
            assert_eq!(sent, ["Key(232, true)", "Key(232, false)", "Key(162, false)"], "{text}");
        }
    }

    #[test]
    fn held_asks_for_the_keys_of_the_user() {
        assert_eq!(play("move held(5) held(6)"), ["Move(1, 0)"]);
    }

    #[test]
    fn nothing_after_bad_input_is_read() {
        let (sender, receiver) = channel();
        read_input("foo\ntype a\n".as_bytes(), sender);
        let events: Vec<Event> = receiver.iter().collect();
        assert!(matches!(&events[..], [Event::Error(_)]), "{}", events.len());
    }

    /// Runs a script with input that arrived before it started.
    fn play_input(text: &str, input: &str) -> Result<Vec<String>, String> {
        let (sender, receiver) = channel();
        read_input(input.as_bytes(), sender);
        play_with(text, receiver.iter().collect())
    }

    #[test]
    fn input_sets_variables_and_runs_commands_in_order() {
        let text = "x = 0\nwhile x == 0\nend\nmove x x";
        assert_eq!(play_input(text, "x = 3\n").unwrap(), ["Move(3, 3)"]);
        let input = "repeat 2\r\ntype a\r\nwait 1\r\nend\r\ntype b\r\n";
        assert_eq!(play_input("", input).unwrap(), ["Paste(\"a\")", "Paste(\"a\")", "Paste(\"b\")"]);
    }

    #[test]
    fn bad_input_stops_the_script() {
        for (input, error) in [
            ("type a\nfoo\ntype b", "Input line 2: can't understand 'foo'"),
            ("on x\nend", "Input line 2: 'on', 'remap' and 'function' only work in the script itself"),
            ("remap a b", "Input line 1: 'on', 'remap' and 'function' only work in the script itself"),
            ("function f()\nend", "Input line 2: 'on', 'remap' and 'function' only work in the script itself"),
            (
                "if held(a)\nend",
                "Input line 1: 'held' only works in the script itself. Input can call a function that uses it",
            ),
            ("f()", "Line 1: (of the input) unknown function 'f'"),
            ("repeat 2", "Input: Line 1: this block has no 'end'"),
            ("wait y", "Line 1: (of the input) unknown variable 'y'"),
        ] {
            assert_eq!(play_input("", input).unwrap_err(), error);
        }
    }

    #[test]
    fn documented_scripts_are_valid() {
        for (text, count) in [(include_str!("../README.md"), 1), (include_str!("../DOCS.md"), 20)] {
            let text = text.replace("\r\n", "\n");
            let blocks = text.split("```").skip(1).step_by(2);
            let scripts: Vec<_> = blocks.filter_map(|b| b.strip_prefix('\n')).map(parse).collect();
            assert_eq!(scripts.len(), count);
            scripts.into_iter().for_each(|s| _ = s.unwrap());
        }
    }

    #[test]
    fn errors_while_running_name_the_line() {
        assert_eq!(try_play("x = 1\ntype {y}"), Err("Line 2: unknown variable 'y'".into()));
        assert_eq!(try_play("repeat 1\nwait 0 - 5\nend"), Err("Line 2: can't wait -5 ms".into()));
    }

    /// Runs a script whose every action takes `slow` ms, and returns the total time.
    fn time(text: &str, slow: u32) -> u64 {
        let clock = Clock::new();
        let send = |_: Action| {
            clock.pass(slow.into());
            Ok(())
        };
        play_on(&clock, text, &AtomicBool::new(false), send).unwrap();
        clock.ms.get().round() as u64
    }

    #[test]
    fn lag_does_not_shorten_holds_gaps_and_short_waits() {
        for lag in [0, 10, 25, 45] {
            let clock = Clock::new();
            let mut times = Vec::new();
            let text = "move 1 1\npress a\nmove 1 1\ntype 22\nmove 1 1\ndown a\nwait 60\nup a\nwait 30\npress a";
            let send = |action: Action| {
                match action {
                    Action::Key(..) => times.push(clock.ms.get()),
                    _ => clock.pass(lag.into()),
                }
                Ok(())
            };
            play_on(&clock, text, &AtomicBool::new(false), send).unwrap();
            // press down and up, then down and up for both characters
            let expected = [(0, 1, 20.0), (2, 3, 20.0), (3, 4, 20.0), (4, 5, 20.0), (6, 7, 60.0), (7, 8, 30.0)];
            for (from, to, wanted) in expected {
                let ms = times[to] - times[from];
                // The clock counts whole nanoseconds.
                assert!(ms >= wanted - 0.001, "lag {lag}, {from} to {to}: {ms}");
            }
        }
    }

    #[test]
    fn a_late_command_shortens_long_waits_and_glides() {
        // 4 x 140 plus the last action. Without catching up it would be 4 x 170.
        assert_eq!(time("repeat 4\nwait 140\nmove 1 1\nend", 30), 590);
        // 10 steps of 8 ms plus the last action. Without catching up it would be 10 x 14.
        assert_eq!(time("move 40 20 80", 6), 86);
    }

    #[test]
    fn a_long_stall_does_not_swallow_the_next_wait() {
        assert_eq!(time("move 1 1\nwait 30", 100), 130);
        // Above 100 ms, catching up may shorten a wait.
        assert_eq!(time("move 1 1\nwait 200", 150), 350);
        assert_eq!(time("move 1 1\nwait 200", 40), 200);
    }

    #[test]
    fn endless_loops_take_at_least_1ms_per_pass() {
        let (stop, clock, mut passes) = (AtomicBool::new(false), Clock::new(), 0);
        let send = |_: Action| {
            passes += 1;
            stop.store(clock.ms.get() >= 100.0, Ordering::Relaxed);
            Ok(())
        };
        play_on(&clock, "repeat\nmove 1 1\nend", &stop, send).unwrap();
        assert_eq!(passes, 101);
    }

    #[test]
    fn repeats() {
        assert_eq!(play("repeat 2\nmove 1 2\nend\ntype x"), ["Move(1, 2)", "Move(1, 2)", "Paste(\"x\")"]);
    }
}
