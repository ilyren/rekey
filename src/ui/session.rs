//! Recording and playing, and the hooks that see real input meanwhile.

use super::controls::*;
use super::{WM_PLAY_DONE, document, error, idle_status, is_auto, key_labels, script_error};
use crate::input;
use crate::keys::{self, EXT, Key};
use crate::player::{self, Action, Event, Player};
use crate::recorder::Recorder;
use crate::script;
use crate::triggers::{Reaction, Triggers};
use std::cell::{Cell, RefCell};
use std::io::Error;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::System::Diagnostics::Debug::Beep;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::Input::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

/// Pitch and milliseconds. Heard in games, where the window can't be seen.
type Sound = &'static [(u32, u32)];
const STARTED: Sound = &[(880, 80)];
const ENDED: Sound = &[(440, 80)];
const REFUSED: Sound = &[(220, 60), (220, 60)];

/// Tells the player to end.
static STOP: AtomicBool = AtomicBool::new(false);

enum Session {
    Idle,
    Recording(Recording),
    Playing(Playing),
}

struct Recording {
    start: Instant,
    recorder: Recorder,
    // These end with the recording.
    _hooks: Hooks,
    _raw_mouse: Option<RawMouse>,
    _stop_keys: ModifiedHotkey,
}

struct Playing {
    player: JoinHandle<Result<(), String>>,
    listening: Option<Listening>,
    /// Whether it started from our window, and not with the stop key in another program.
    from_window: bool,
    _stop_keys: ModifiedHotkey,
}

/// What the script that is playing wants to know about real input.
struct Listening {
    triggers: Triggers,
    /// Keeps the script running, so there is none if it only uses `held`.
    events: Option<Sender<Event>>,
    hooks: Hooks,
}

thread_local! {
    static SESSION: RefCell<Session> = const { RefCell::new(Session::Idle) };
    static HAS_STOP_KEY: Cell<bool> = const { Cell::new(false) };
}

pub fn is_recording() -> bool {
    SESSION.with_borrow(|s| matches!(s, Session::Recording(_)))
}

pub fn is_playing() -> bool {
    SESSION.with_borrow(|s| matches!(s, Session::Playing(_)))
}

pub fn stop_playing() {
    STOP.store(true, Ordering::Relaxed);
}

/// Returns whether the key now belongs to rekey.
pub fn take_record_key(hwnd: HWND) -> bool {
    unsafe { RegisterHotKey(hwnd, RECORD, MOD_NOREPEAT, keys::control_keys().record.into()) != 0 }
}

/// The stop key has to be able to stop every script, so nothing plays without it.
pub fn take_stop_key(hwnd: HWND) -> Result<(), String> {
    if !HAS_STOP_KEY.get() {
        if unsafe { RegisterHotKey(hwnd, PLAY, MOD_NOREPEAT, keys::control_keys().stop.into()) } == 0 {
            let e = Error::last_os_error();
            let (_, stop) = key_labels();
            return Err(format!("Can't play scripts without {stop} to stop them. Is another rekey open? {e}"));
        }
        HAS_STOP_KEY.set(true);
    }
    Ok(())
}

/// A control key together with Ctrl, Shift and the like. A plain hotkey doesn't react while one of them is held, by the
/// user or by a script. Only taken while needed, because other programs use combinations like Shift+F10.
struct ModifiedHotkey {
    hwnd: HWND,
    id: i32,
}

impl ModifiedHotkey {
    /// All combinations of the four modifiers.
    const MODIFIERS: std::ops::RangeInclusive<u32> = 1..=MOD_ALT | MOD_CONTROL | MOD_SHIFT | MOD_WIN;

    fn new(hwnd: HWND, id: i32, key: Key) -> Self {
        for modifiers in Self::MODIFIERS {
            // Another program may have some of them. The plain key is what counts.
            unsafe { RegisterHotKey(hwnd, Self::id(id, modifiers), modifiers | MOD_NOREPEAT, key.into()) };
        }
        ModifiedHotkey { hwnd, id }
    }

    fn id(id: i32, modifiers: u32) -> i32 {
        id | (modifiers as i32) << 8
    }
}

impl Drop for ModifiedHotkey {
    fn drop(&mut self) {
        for modifiers in Self::MODIFIERS {
            unsafe { UnregisterHotKey(self.hwnd, Self::id(self.id, modifiers)) };
        }
    }
}

/// The control that a WM_HOTKEY message stands for.
pub fn hotkey_control(id: WPARAM) -> i32 {
    (id & 0xFF) as i32
}

pub fn toggle_record(hwnd: HWND) {
    if is_auto() {
        return;
    }
    if is_playing() {
        return play_sound(hwnd, REFUSED);
    }
    if is_recording() {
        if let Session::Recording(recording) = SESSION.replace(Session::Idle) {
            finish_recording(hwnd, recording);
        }
        return;
    }
    let relative = is_checked(hwnd, RELATIVE);
    let start = || -> Result<Recording, String> {
        Ok(Recording {
            _hooks: Hooks::new(true)?,
            _raw_mouse: if relative { Some(RawMouse::new(hwnd)?) } else { None },
            _stop_keys: ModifiedHotkey::new(hwnd, RECORD, keys::control_keys().record),
            recorder: Recorder::new(fps(hwnd), relative),
            start: Instant::now(),
        })
    };
    match start() {
        Ok(recording) => SESSION.set(Session::Recording(recording)),
        Err(e) => return error(hwnd, &e),
    }
    show_state(hwnd, &format!("Recording. Press {} to stop.", key_labels().0));
    play_sound(hwnd, STARTED);
    unsafe { ShowWindow(hwnd, SW_MINIMIZE) };
}

fn finish_recording(hwnd: HWND, recording: Recording) {
    let Recording { recorder, _hooks: hooks, _raw_mouse: raw_mouse, _stop_keys: stop_keys, .. } = recording;
    drop((hooks, raw_mouse, stop_keys));
    play_sound(hwnd, ENDED);
    let text = recorder.finish(is_checked(hwnd, EXACT));
    show_state(hwnd, &idle_status());
    restore(hwnd);
    if text.is_empty() {
        return show_state(hwnd, "Nothing was recorded.");
    }
    document::show_recording(hwnd, &text);
    show_state(hwnd, &format!("Recorded, including everything you typed. {} plays it back.", key_labels().1));
}

pub fn toggle_play(hwnd: HWND) {
    if is_recording() {
        return play_sound(hwnd, REFUSED);
    }
    if is_playing() {
        return stop_playing();
    }
    let text = get_text(control(hwnd, TEXT));
    if text.trim().is_empty() && !is_auto() {
        play_sound(hwnd, REFUSED);
        let (record, _) = key_labels();
        return show_state(hwnd, &format!("Nothing to play. Press {record} to record, or write a script here."));
    }
    let script = match script::parse(&text) {
        Ok(script) => script,
        Err(e) => return script_error(hwnd, &e),
    };
    match start_playing(hwnd, script) {
        Ok(playing) => SESSION.set(Session::Playing(playing)),
        Err(e) => return error(hwnd, &e),
    }
    show_state(hwnd, &format!("Playing. Press {} to stop.", key_labels().1));
    play_sound(hwnd, STARTED);
}

fn start_playing(hwnd: HWND, script: script::Script) -> Result<Playing, String> {
    take_stop_key(hwnd)?;
    let (sender, events) = channel();
    let input_sender = is_auto().then(|| sender.clone());
    let triggers = Triggers::new(&script);
    let listening = match triggers.needs() {
        Some(needs) => {
            input::HELD.iter().for_each(|key| key.store(false, Ordering::Relaxed));
            let events = needs.keep_running.then_some(sender);
            Some(Listening { hooks: Hooks::new(needs.mouse)?, triggers, events })
        }
        None => {
            // The script would wait for it forever.
            drop(sender);
            None
        }
    };
    if let Some(sender) = input_sender {
        thread::spawn(move || player::read_input(std::io::stdin().lock(), sender));
    }
    STOP.store(false, Ordering::Relaxed);
    let stop_keys = ModifiedHotkey::new(hwnd, PLAY, keys::control_keys().stop);
    let from_window = unsafe { GetForegroundWindow() } == hwnd;
    if !is_auto() {
        unsafe { ShowWindow(hwnd, SW_MINIMIZE) };
    }
    let window = hwnd as usize;
    let player = thread::Builder::new().stack_size(player::STACK_SIZE).spawn(move || {
        // Give the window underneath time to take focus after ours minimizes.
        thread::sleep(Duration::from_millis(200));
        let result = Player::new(&script, &events, &STOP, &mut input::Windows).play();
        unsafe { PostMessageW(window as HWND, WM_PLAY_DONE, 0, 0) };
        result
    });
    let player = player.map_err(|e| format!("Can't start playing: {e}"))?;
    Ok(Playing { player, listening, from_window, _stop_keys: stop_keys })
}

/// Waits for the player, which has ended or been told to. Returns its result, and whether it started from our window.
fn end_playing() -> Option<(thread::Result<Result<(), String>>, bool)> {
    let Session::Playing(Playing { player, listening, from_window, .. }) = SESSION.replace(Session::Idle) else {
        return None;
    };
    if let Some(Listening { triggers, hooks, .. }) = listening {
        // First, so that no remap goes down after they are released.
        drop(hooks);
        for key in triggers.held_remaps() {
            // Nothing is left to report to: the script has already ended.
            let _ = input::send(Action::Key(key, false));
        }
    }
    Some((player.join(), from_window))
}

/// The player has ended by itself.
pub fn play_done(hwnd: HWND) {
    let Some((result, from_window)) = end_playing() else { return };
    let status = match result {
        Ok(Ok(())) if !STOP.load(Ordering::Relaxed) => "Finished.",
        Ok(Ok(())) => "Stopped.",
        _ => "Stopped by an error.",
    };
    show_state(hwnd, &format!("{status} {} plays it again.", key_labels().1));
    play_sound(hwnd, ENDED);
    // Don't take the focus from a game that the stop key was pressed in.
    if !is_auto() && from_window {
        restore(hwnd);
    }
    if let Ok(Err(e)) = result {
        script_error(hwnd, &e);
    }
    if is_auto() {
        unsafe { PostQuitMessage(0) };
    }
}

/// Lets the player release held keys before the process ends.
pub fn quit() {
    stop_playing();
    // Its errors have nowhere to go anymore.
    _ = end_playing();
}

/// See all input before other programs do.
struct Hooks(Vec<HHOOK>);

impl Hooks {
    fn new(mouse: bool) -> Result<Self, String> {
        let mut hooks = Hooks(Vec::new());
        let wanted: [(WINDOWS_HOOK_ID, HOOKPROC, bool); 2] =
            [(WH_KEYBOARD_LL, Some(keyboard_hook), true), (WH_MOUSE_LL, Some(mouse_hook), mouse)];
        for (kind, callback, _) in wanted.into_iter().filter(|w| w.2) {
            let hook = unsafe { SetWindowsHookExW(kind, callback, GetModuleHandleW(null()), 0) };
            if hook.is_null() {
                return Err(format!("Can't watch input: {}", Error::last_os_error()));
            }
            hooks.0.push(hook);
        }
        Ok(hooks)
    }
}

impl Drop for Hooks {
    fn drop(&mut self) {
        self.0.iter().for_each(|&hook| _ = unsafe { UnhookWindowsHookEx(hook) });
    }
}

/// While it exists, WM_INPUT messages bring the movement the mouse itself reports.
struct RawMouse;

impl RawMouse {
    fn new(hwnd: HWND) -> Result<Self, String> {
        if !Self::register(RIDEV_INPUTSINK, hwnd) {
            return Err(format!("Can't record relative mouse movement: {}", Error::last_os_error()));
        }
        Ok(RawMouse)
    }

    fn register(flags: RAWINPUTDEVICE_FLAGS, target: HWND) -> bool {
        let device = RAWINPUTDEVICE {
            usUsagePage: 1, // generic desktop
            usUsage: 2,     // mouse
            dwFlags: flags,
            hwndTarget: target,
        };
        unsafe { RegisterRawInputDevices(&device, 1, size_of::<RAWINPUTDEVICE>() as u32) != 0 }
    }
}

impl Drop for RawMouse {
    fn drop(&mut self) {
        Self::register(RIDEV_REMOVE, null_mut());
    }
}

/// Runs hotkeys and remaps. Returns whether to hide the key from other programs.
fn trigger(key: Key, down: bool) -> bool {
    let reaction = SESSION.with_borrow_mut(|session| {
        let Session::Playing(Playing { listening: Some(l), .. }) = session else { return None };
        input::HELD[usize::from(key)].store(down, Ordering::Relaxed);
        Some((l.triggers.key_event(key, down), l.events.clone()?))
    });
    // A failed send means the script has ended, and these hooks are about to go too.
    match reaction {
        None | Some((Reaction::Pass, _)) => return false,
        Some((Reaction::Block, _)) => {}
        Some((Reaction::Run(i), events)) => _ = events.send(Event::Hotkey(i)),
        Some((Reaction::Send(to), events)) => {
            if let Err(e) = input::send(Action::Key(to, down)) {
                _ = events.send(Event::Error(e));
            }
        }
    }
    true
}

pub fn record_raw_move(lparam: LPARAM) {
    unsafe {
        let mut input: RAWINPUT = std::mem::zeroed();
        let mut size = size_of::<RAWINPUT>() as u32;
        let header = size_of::<RAWINPUTHEADER>() as u32;
        let read = GetRawInputData(lparam as HRAWINPUT, RID_INPUT, (&raw mut input).cast(), &mut size, header);
        if read == u32::MAX || input.header.dwType != RIM_TYPEMOUSE {
            return;
        }
        let mouse = input.data.mouse;
        // Tablets and remote desktops report positions, not movement.
        let moved = mouse.lLastX != 0 || mouse.lLastY != 0;
        if moved && mouse.usFlags & MOUSE_MOVE_ABSOLUTE == 0 {
            with_recorder(|r, t| r.mouse_move_by(t, mouse.lLastX, mouse.lLastY));
        }
    }
}

fn with_recorder(f: impl FnOnce(&mut Recorder, u64)) {
    SESSION.with_borrow_mut(|session| {
        if let Session::Recording(r) = session {
            f(&mut r.recorder, r.start.elapsed().as_millis() as u64);
        }
    });
}

unsafe extern "system" fn keyboard_hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        if code == HC_ACTION as i32 {
            let info = &*(lparam as *const KBDLLHOOKSTRUCT);
            let vk = info.vkCode as u16;
            let keys = keys::control_keys();
            if vk != keys.record && vk != keys.stop {
                let key = if info.flags & LLKHF_EXTENDED != 0 { vk | EXT } else { vk };
                let down = info.flags & LLKHF_UP == 0;
                with_recorder(|r, t| {
                    let translate = |shift, altgr| {
                        input::translate(vk, info.scanCode, shift, altgr, input::caps_lock(), input::layout())
                    };
                    let typed = if down { r.typed(key, translate) } else { None };
                    r.key(t, key, down, typed);
                });
                // Ignore keys that scripts send, or they could set each other off forever.
                if info.flags & LLKHF_INJECTED == 0 && trigger(key, down) {
                    return 1;
                }
            }
        }
        CallNextHookEx(null_mut(), code, wparam, lparam)
    }
}

unsafe extern "system" fn mouse_hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        if code == HC_ACTION as i32 {
            let info = &*(lparam as *const MSLLHOOKSTRUCT);
            let POINT { x, y } = info.pt;
            let data = (info.mouseData >> 16) as u16;
            let xbutton = data.wrapping_add(VK_XBUTTON1 - 1);
            let button = match wparam as u32 {
                WM_LBUTTONDOWN => Some((VK_LBUTTON, true)),
                WM_LBUTTONUP => Some((VK_LBUTTON, false)),
                WM_RBUTTONDOWN => Some((VK_RBUTTON, true)),
                WM_RBUTTONUP => Some((VK_RBUTTON, false)),
                WM_MBUTTONDOWN => Some((VK_MBUTTON, true)),
                WM_MBUTTONUP => Some((VK_MBUTTON, false)),
                WM_XBUTTONDOWN => Some((xbutton, true)),
                WM_XBUTTONUP => Some((xbutton, false)),
                _ => None,
            };
            if let Some((key, down)) = button {
                with_recorder(|r, t| r.mouse_button(t, x, y, key, down));
                if info.flags & LLMHF_INJECTED == 0 && trigger(key, down) {
                    return 1;
                }
            }
            with_recorder(|r, t| match wparam as u32 {
                WM_MOUSEMOVE => r.mouse_move(t, x, y),
                WM_MOUSEWHEEL => r.scroll(t, x, y, data as i16, false),
                WM_MOUSEHWHEEL => r.scroll(t, x, y, data as i16, true),
                _ => {}
            });
        }
        CallNextHookEx(null_mut(), code, wparam, lparam)
    }
}

fn play_sound(hwnd: HWND, sound: Sound) {
    if is_auto() || !is_checked(hwnd, SOUNDS) {
        return;
    }
    // Beep waits until the tone ends, which would hold up the hooks. Without a thread there is just no sound.
    _ = thread::Builder::new().spawn(|| sound.iter().for_each(|&(pitch, ms)| _ = unsafe { Beep(pitch, ms) }));
}
