//! The window, the global hotkeys and the recording hooks.

use crate::input;
use crate::options;
use crate::player::{self, Action, Event, Player};
use crate::recorder::Recorder;
use crate::script::{self, EXT, Key};
use crate::triggers::{Reaction, Triggers};
use std::cell::{Cell, RefCell};
use std::ffi::OsString;
use std::io::{Error, ErrorKind, Write};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::PathBuf;
use std::ptr::{null, null_mut};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Dwm::{DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute};
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::Diagnostics::Debug::Beep;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows_sys::Win32::System::SystemServices::{SS_CENTERIMAGE, SS_NOPREFIX, SS_NOTIFY, SS_RIGHT};
use windows_sys::Win32::UI::Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW};
use windows_sys::Win32::UI::Controls::Dialogs::*;
use windows_sys::Win32::UI::Controls::*;
use windows_sys::Win32::UI::HiDpi::*;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::Input::*;
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::*;
use windows_sys::core::{BOOL, PCWSTR};
use windows_sys::w;

// Control ids. 1 and 2 are reserved for OK and Cancel.
const RECORD: i32 = 10;
const PLAY: i32 = 11;
const OPEN: i32 = 12;
const SAVE: i32 = 13;
const SAVE_AS: i32 = 14;
const HELP: i32 = 15;
const SOUNDS: i32 = 16;
const OPTIONS_LABEL: i32 = 17;
const FPS_LABEL: i32 = 18;
const FPS: i32 = 19;
const TEXT: i32 = 20;
const EXACT: i32 = 21;
const RELATIVE: i32 = 22;
const TEXT_LABEL: i32 = 23;
const LINE: i32 = 24;
const STATUS: i32 = 25;

/// Smallest width of the window, at 96 DPI and normal text size.
const MIN_WIDTH: i32 = 640;
const DEFAULT_FPS: u64 = 30;

// Dark mode, as 0xBBGGRR.
const DARK_WINDOW: COLORREF = 0x202020;
const DARK_FIELD: COLORREF = 0x2B2B2B;
const DARK_TEXT: COLORREF = 0xF0F0F0;
const DARK_DISABLED_TEXT: COLORREF = 0x909090;

const WM_PLAY_DONE: u32 = WM_APP;
const DOCS_URL: PCWSTR = w!("https://github.com/ilyren/rekey/blob/main/DOCS.md");

/// Pitch and milliseconds. Heard in games, where the window can't be seen.
type Sound = &'static [(u32, u32)];
const STARTED: Sound = &[(880, 80)];
const ENDED: Sound = &[(440, 80)];
const REFUSED: Sound = &[(220, 60), (220, 60)];

/// Set by `--play`: play right away, take commands from stdin, print errors, and quit when done.
static AUTO: AtomicBool = AtomicBool::new(false);
static FAILED: AtomicBool = AtomicBool::new(false);
static STOP: AtomicBool = AtomicBool::new(false);
static HAS_STOP_KEY: AtomicBool = AtomicBool::new(false);

struct Recording {
    start: Instant,
    recorder: Recorder,
    hooks: Vec<HHOOK>,
}

/// What the script that is playing wants to know about real input.
struct Listening {
    triggers: Triggers,
    /// Keeps the script running, so there is none if it only uses `held`.
    events: Option<Sender<Event>>,
    hooks: Vec<HHOOK>,
}

thread_local! {
    static RECORDING: RefCell<Option<Recording>> = const { RefCell::new(None) };
    static LISTENING: RefCell<Option<Listening>> = const { RefCell::new(None) };
    static PLAYING: RefCell<Option<JoinHandle<Result<(), String>>>> = const { RefCell::new(None) };
    /// Whether playing started from our window, and not with the stop key in another program.
    static PLAYED_FROM_WINDOW: Cell<bool> = const { Cell::new(false) };
    /// The control to focus when the window becomes active again.
    static LAST_FOCUS: Cell<HWND> = const { Cell::new(null_mut()) };
    /// The text is a recording that nobody has edited, so the next one can replace it without asking.
    static UNTOUCHED_RECORDING: Cell<bool> = const { Cell::new(false) };
    static DARK: Cell<bool> = const { Cell::new(false) };
    static TOOLTIP: Cell<HWND> = const { Cell::new(null_mut()) };
    static SHOWN_LINE: Cell<isize> = const { Cell::new(0) };
    static PATH: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
}

/// Returns the exit code.
pub fn run() -> i32 {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    // Known before the rest, because it decides where errors go.
    AUTO.store(args.iter().any(|arg| arg == "--play"), Ordering::Relaxed);
    let options = match options::parse(args) {
        Ok(options) => options,
        Err(e) => {
            error(null_mut(), &e);
            return 1;
        }
    };
    script::CONTROL_KEYS.get_or_init(|| options.keys);
    let (record_key, stop_key) = key_labels();
    unsafe {
        let icc = INITCOMMONCONTROLSEX {
            dwSize: size_of::<INITCOMMONCONTROLSEX>() as u32,
            dwICC: ICC_STANDARD_CLASSES | ICC_WIN95_CLASSES,
        };
        InitCommonControlsEx(&icc);

        let class = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: GetModuleHandleW(null()),
            // From app.ico, see build.rs.
            hIcon: LoadIconW(GetModuleHandleW(null()), 1 as PCWSTR),
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            hbrBackground: (COLOR_BTNFACE + 1) as usize as HBRUSH,
            lpszClassName: w!("rekey"),
            ..std::mem::zeroed()
        };
        RegisterClassW(&class);
        let dpi = GetDpiForSystem() as i32 * text_percent() / 100;
        let hwnd = CreateWindowExW(
            0,
            class.lpszClassName,
            w!("rekey"),
            WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            MIN_WIDTH * dpi / 96,
            460 * dpi / 96,
            null_mut(),
            null_mut(),
            class.hInstance,
            null(),
        );
        if hwnd.is_null() {
            error(hwnd, &format!("Can't create the window: {}", Error::last_os_error()));
            return 1;
        }
        ShowWindow(hwnd, if is_auto() { SW_SHOWMINNOACTIVE } else { SW_SHOWNORMAL });
        // With --play there is nothing to record, and playing takes the stop key itself.
        if !is_auto() {
            let can_record = RegisterHotKey(hwnd, RECORD, MOD_NOREPEAT, options.keys.record.into()) != 0;
            match (can_record, take_stop_key(hwnd)) {
                (true, Ok(())) => {}
                (true, Err(e)) => error(hwnd, &e),
                (false, Ok(())) => error(
                    hwnd,
                    &format!(
                        "{record_key} won't work, because another program uses it. Close that program and open rekey again, or use the Record button."
                    ),
                ),
                (false, Err(_)) => error(
                    hwnd,
                    &format!(
                        "{record_key} and {stop_key} are already in use, most likely by another rekey. Close it, then open this one again."
                    ),
                ),
            }
        }
        if let Some(path) = options.path {
            load(hwnd, path);
        }
        if is_auto() {
            if !FAILED.load(Ordering::Relaxed) {
                toggle_play(hwnd);
            }
            if !is_playing() {
                return 1;
            }
        }

        let shortcut = |modifiers, key: u16, id: i32| ACCEL { fVirt: FVIRTKEY | modifiers, key, cmd: id as u16 };
        let shortcuts = [
            shortcut(FCONTROL, VK_O, OPEN),
            shortcut(FCONTROL, VK_S, SAVE),
            shortcut(FCONTROL | FSHIFT, VK_S, SAVE_AS),
            shortcut(0, VK_F1, HELP),
        ];
        let shortcuts = CreateAcceleratorTableW(shortcuts.as_ptr(), shortcuts.len() as i32);

        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            // A multiline edit control closes its parent window on Esc.
            if msg.message == WM_KEYDOWN && msg.wParam == VK_ESCAPE as usize {
                continue;
            }
            if TranslateAcceleratorW(hwnd, shortcuts, &msg) == 0 && IsDialogMessageW(hwnd, &msg) == 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            show_line(hwnd);
        }
    }
    stop_listening();
    // Let the player release held keys before the process ends.
    STOP.store(true, Ordering::Relaxed);
    if let Some(thread) = PLAYING.take() {
        let _ = thread.join();
    }
    (is_auto() && FAILED.load(Ordering::Relaxed)).into()
}

/// The names of the record and stop keys, as the window shows them.
fn key_labels() -> (String, String) {
    let keys = script::control_keys();
    (script::key_name(keys.record).to_uppercase(), script::key_name(keys.stop).to_uppercase())
}

fn idle_status() -> String {
    let (record, stop) = key_labels();
    format!("Ready. {record} records, {stop} plays, from any window.")
}

/// The stop key has to be able to stop every script, so nothing plays without it.
fn take_stop_key(hwnd: HWND) -> Result<(), String> {
    if !HAS_STOP_KEY.load(Ordering::Relaxed) {
        if unsafe { RegisterHotKey(hwnd, PLAY, MOD_NOREPEAT, script::control_keys().stop.into()) } == 0 {
            let e = Error::last_os_error();
            let (_, stop) = key_labels();
            return Err(format!("Can't play scripts without {stop} to stop them. Is another rekey open? {e}"));
        }
        HAS_STOP_KEY.store(true, Ordering::Relaxed);
    }
    Ok(())
}

fn is_auto() -> bool {
    AUTO.load(Ordering::Relaxed)
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_CREATE => {
                create_controls(hwnd);
                set_fonts(hwnd);
                update_theme(hwnd);
            }
            WM_SIZE => layout(hwnd),
            WM_SETTINGCHANGE => {
                update_theme(hwnd);
                return DefWindowProcW(hwnd, msg, wparam, lparam);
            }
            WM_ERASEBKGND if DARK.get() => {
                let mut client: RECT = std::mem::zeroed();
                GetClientRect(hwnd, &mut client);
                fill(wparam as HDC, &client, DARK_WINDOW);
                return 1;
            }
            // Edit controls send WM_CTLCOLORSTATIC while they are disabled.
            WM_CTLCOLOREDIT | WM_CTLCOLORSTATIC | WM_CTLCOLORBTN if DARK.get() => {
                let hdc = wparam as HDC;
                let is_field = [TEXT, FPS].iter().any(|&id| control(hwnd, id) == lparam as HWND);
                let color = if is_field { DARK_FIELD } else { DARK_WINDOW };
                SetTextColor(hdc, DARK_TEXT);
                SetBkColor(hdc, color);
                SetDCBrushColor(hdc, color);
                return GetStockObject(DC_BRUSH) as LRESULT;
            }
            WM_NOTIFY if DARK.get() => {
                let header = &*(lparam as *const NMHDR);
                if header.code == NM_CUSTOMDRAW && [EXACT, RELATIVE, SOUNDS].contains(&(header.idFrom as i32)) {
                    return draw_dark_checkbox(&*(lparam as *const NMCUSTOMDRAW)) as LRESULT;
                }
                return DefWindowProcW(hwnd, msg, wparam, lparam);
            }
            WM_DPICHANGED => {
                set_fonts(hwnd);
                let r = &*(lparam as *const RECT);
                let flags = SWP_NOZORDER | SWP_NOACTIVATE;
                SetWindowPos(hwnd, null_mut(), r.left, r.top, r.right - r.left, r.bottom - r.top, flags);
            }
            WM_GETMINMAXINFO => {
                let info = &mut *(lparam as *mut MINMAXINFO);
                let dpi = scaled_dpi(hwnd);
                info.ptMinTrackSize = POINT { x: MIN_WIDTH * dpi / 96, y: 260 * dpi / 96 };
            }
            // Disabled means a message box or file dialog is open.
            WM_HOTKEY if IsWindowEnabled(hwnd) != 0 => command(hwnd, wparam as i32),
            WM_COMMAND => match ((wparam & 0xFFFF) as i32, (wparam >> 16) as u32) {
                (TEXT, EN_CHANGE) => text_changed(hwnd),
                // 1 means a keyboard shortcut.
                (id, BN_CLICKED | 1) => command(hwnd, id),
                _ => {}
            },
            WM_ACTIVATE => {
                let focus = GetFocus();
                if (wparam & 0xFFFF) as u32 == WA_INACTIVE && IsChild(hwnd, focus) != 0 {
                    LAST_FOCUS.set(focus);
                }
                return DefWindowProcW(hwnd, msg, wparam, lparam);
            }
            WM_SETFOCUS => focus_control(hwnd),
            WM_INPUT => {
                record_raw_move(lparam);
                return DefWindowProcW(hwnd, msg, wparam, lparam);
            }
            WM_PLAY_DONE => {
                stop_listening();
                let result = PLAYING.take().map(|thread| thread.join());
                let status = match result {
                    Some(Ok(Ok(()))) if !STOP.load(Ordering::Relaxed) => "Finished.",
                    Some(Ok(Ok(()))) => "Stopped.",
                    _ => "Stopped by an error.",
                };
                show_state(hwnd, &format!("{status} {} plays it again.", key_labels().1));
                play_sound(hwnd, ENDED);
                // Don't take the focus from a game that the stop key was pressed in.
                if !is_auto() && PLAYED_FROM_WINDOW.get() {
                    restore(hwnd);
                }
                if let Some(Ok(Err(e))) = result {
                    script_error(hwnd, &e);
                }
                if is_auto() {
                    PostQuitMessage(0);
                }
            }
            WM_CLOSE => {
                STOP.store(true, Ordering::Relaxed);
                if can_close(hwnd) {
                    DestroyWindow(hwnd);
                }
            }
            // Signing out doesn't send WM_CLOSE. Disabled means that a dialog is already open.
            WM_QUERYENDSESSION => {
                STOP.store(true, Ordering::Relaxed);
                let can_end = if IsWindowEnabled(hwnd) != 0 { can_close(hwnd) } else { !is_unsaved(hwnd) };
                return can_end.into();
            }
            WM_DESTROY => PostQuitMessage(0),
            _ => return DefWindowProcW(hwnd, msg, wparam, lparam),
        }
        0
    }
}

fn command(hwnd: HWND, id: i32) {
    match id {
        // Shortcuts arrive even while the buttons are disabled.
        OPEN | SAVE | SAVE_AS if is_recording() || is_playing() => {}
        RECORD => toggle_record(hwnd),
        PLAY => toggle_play(hwnd),
        OPEN if can_discard(hwnd) => {
            if let Some(path) = pick_file(hwnd, false) {
                load(hwnd, path);
            }
        }
        SAVE => _ = save(hwnd, false),
        SAVE_AS => _ = save(hwnd, true),
        HELP => open_docs(hwnd),
        _ => {}
    }
}

fn is_recording() -> bool {
    RECORDING.with_borrow(|r| r.is_some())
}

fn is_playing() -> bool {
    PLAYING.with_borrow(|p| p.is_some())
}

fn toggle_record(hwnd: HWND) {
    if is_auto() {
        return;
    }
    if is_playing() {
        return play_sound(hwnd, REFUSED);
    }
    if let Some(recording) = RECORDING.take() {
        unhook(&recording.hooks);
        // Fails harmlessly if relative recording was off.
        watch_raw_mouse(hwnd, false);
        play_sound(hwnd, ENDED);
        let text = recording.recorder.finish(is_checked(hwnd, EXACT));
        show_state(hwnd, &idle_status());
        restore(hwnd);
        if text.is_empty() {
            show_state(hwnd, "Nothing was recorded.");
        } else {
            // Ctrl+Z only goes back one step, so it can't be the only way to get unsaved changes back.
            let question = w!("The recording replaces the script in the window. Save your changes to it first?");
            while is_unsaved(hwnd)
                && !UNTOUCHED_RECORDING.get()
                && ask(hwnd, question, MB_YESNO) == IDYES
                && !save(hwnd, false)
            {}
            let text = wide(&text.replace('\n', "\r\n"));
            unsafe {
                // Replacing the selection, unlike setting the text, lets Ctrl+Z bring the old script back.
                SendMessageW(control(hwnd, TEXT), EM_SETSEL, 0, -1);
                SendMessageW(control(hwnd, TEXT), EM_REPLACESEL, 1, text.as_ptr() as LPARAM);
                SendMessageW(control(hwnd, TEXT), EM_SETMODIFY, 1, 0);
            }
            UNTOUCHED_RECORDING.set(true);
            // A new recording must not silently save over the previous file.
            set_path(hwnd, None);
            show_state(hwnd, &format!("Recorded, including everything you typed. {} plays it back.", key_labels().1));
        }
        return;
    }

    // Only a blank field fails. An error box would get in the way of a game.
    let fps = get_text(control(hwnd, FPS)).parse().unwrap_or_else(|_| {
        set_text(control(hwnd, FPS), &DEFAULT_FPS.to_string());
        DEFAULT_FPS
    });
    let hooks = match hook_input(true) {
        Ok(hooks) => hooks,
        Err(e) => return error(hwnd, &e),
    };
    let relative = is_checked(hwnd, RELATIVE);
    if relative && !watch_raw_mouse(hwnd, true) {
        let e = Error::last_os_error();
        unhook(&hooks);
        return error(hwnd, &format!("Can't record relative mouse movement: {e}"));
    }
    RECORDING.set(Some(Recording { start: Instant::now(), recorder: Recorder::new(fps, relative), hooks }));
    show_state(hwnd, &format!("Recording. Press {} to stop.", key_labels().0));
    play_sound(hwnd, STARTED);
    unsafe { ShowWindow(hwnd, SW_MINIMIZE) };
}

/// Sees all input before other programs do.
fn hook_input(mouse: bool) -> Result<Vec<HHOOK>, String> {
    let mut hooks = Vec::new();
    let wanted: [(WINDOWS_HOOK_ID, HOOKPROC, bool); 2] =
        [(WH_KEYBOARD_LL, Some(keyboard_hook), true), (WH_MOUSE_LL, Some(mouse_hook), mouse)];
    for (kind, callback, _) in wanted.into_iter().filter(|w| w.2) {
        let hook = unsafe { SetWindowsHookExW(kind, callback, GetModuleHandleW(null()), 0) };
        if hook.is_null() {
            let e = Error::last_os_error();
            unhook(&hooks);
            return Err(format!("Can't watch input: {e}"));
        }
        hooks.push(hook);
    }
    Ok(hooks)
}

fn unhook(hooks: &[HHOOK]) {
    hooks.iter().for_each(|&hook| _ = unsafe { UnhookWindowsHookEx(hook) });
}

fn toggle_play(hwnd: HWND) {
    if is_recording() {
        return play_sound(hwnd, REFUSED);
    }
    if is_playing() {
        STOP.store(true, Ordering::Relaxed);
        return;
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
    if let Err(e) = take_stop_key(hwnd) {
        return error(hwnd, &e);
    }
    let (sender, events) = channel();
    if is_auto() {
        let sender = sender.clone();
        thread::spawn(move || player::read_input(std::io::stdin().lock(), sender));
    }
    let triggers = Triggers::new(&script);
    if !triggers.is_empty() || !script.held_keys.is_empty() {
        input::HELD.iter().for_each(|key| key.store(false, Ordering::Relaxed));
        let events = (!triggers.is_empty()).then_some(sender);
        match hook_input(triggers.use_mouse() || script.held_keys.iter().any(|&key| key <= 6)) {
            Ok(hooks) => LISTENING.set(Some(Listening { triggers, events, hooks })),
            Err(e) => return error(hwnd, &e),
        }
    }
    STOP.store(false, Ordering::Relaxed);
    PLAYED_FROM_WINDOW.set(unsafe { GetForegroundWindow() } == hwnd);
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
    match player {
        Ok(player) => PLAYING.set(Some(player)),
        Err(e) => {
            stop_listening();
            return error(hwnd, &format!("Can't start playing: {e}"));
        }
    }
    show_state(hwnd, &format!("Playing. Press {} to stop.", key_labels().1));
    play_sound(hwnd, STARTED);
}

fn stop_listening() {
    if let Some(listening) = LISTENING.take() {
        unhook(&listening.hooks);
        for key in listening.triggers.held_remaps() {
            // Nothing is left to report to: the script has already ended.
            let _ = input::send(Action::Key(key, false));
        }
    }
}

/// Runs hotkeys and remaps. Returns whether to hide the key from other programs.
fn trigger(key: Key, down: bool) -> bool {
    let reaction = LISTENING.with_borrow_mut(|l| {
        let l = l.as_mut()?;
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

/// Starts or stops WM_INPUT messages with the movement the mouse itself reports.
fn watch_raw_mouse(hwnd: HWND, on: bool) -> bool {
    let device = RAWINPUTDEVICE {
        usUsagePage: 1, // generic desktop
        usUsage: 2,     // mouse
        dwFlags: if on { RIDEV_INPUTSINK } else { RIDEV_REMOVE },
        hwndTarget: if on { hwnd } else { null_mut() },
    };
    unsafe { RegisterRawInputDevices(&device, 1, size_of::<RAWINPUTDEVICE>() as u32) != 0 }
}

fn record_raw_move(lparam: LPARAM) {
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
    RECORDING.with_borrow_mut(|r| {
        if let Some(r) = r {
            f(&mut r.recorder, r.start.elapsed().as_millis() as u64);
        }
    });
}

/// The character a key press types in the focused window.
fn typed_char(r: &Recorder, info: &KBDLLHOOKSTRUCT) -> Option<char> {
    thread_local! { static AFTER_DEAD_KEY: Cell<bool> = const { Cell::new(false) } }
    let held = |vk: u16| r.is_held(vk) || r.is_held(vk | EXT);
    let (ctrl, alt) = (held(VK_LCONTROL) || held(VK_RCONTROL), held(VK_LMENU) || held(VK_RMENU));
    // AltGr arrives as left Ctrl plus right Alt.
    let altgr = r.is_held(VK_LCONTROL) && r.is_held(VK_RMENU | EXT);
    if held(VK_LWIN) || held(VK_RWIN) || ((ctrl || alt) && !altgr) {
        return None;
    }
    let shift = held(VK_LSHIFT) || held(VK_RSHIFT);
    let (len, text) = input::translate(info.vkCode as u16, info.scanCode, shift, altgr, input::layout());
    if len == 0 {
        return None;
    }
    // A dead key changes the next letter, so both have to be played as real keys.
    if AFTER_DEAD_KEY.replace(len < 0) || len != 1 {
        return None;
    }
    char::from_u32(text[0].into()).filter(|c| !c.is_control())
}

unsafe extern "system" fn keyboard_hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        if code == HC_ACTION as i32 {
            let info = &*(lparam as *const KBDLLHOOKSTRUCT);
            let vk = info.vkCode as u16;
            let keys = script::control_keys();
            if vk != keys.record && vk != keys.stop {
                let key = if info.flags & LLKHF_EXTENDED != 0 { vk | EXT } else { vk };
                let down = info.flags & LLKHF_UP == 0;
                with_recorder(|r, t| {
                    let typed = if down { typed_char(r, info) } else { None };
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

fn load(hwnd: HWND, path: PathBuf) {
    match std::fs::read_to_string(&path) {
        Ok(text) => {
            let text = text.trim_start_matches('\u{feff}').replace("\r\n", "\n").replace('\n', "\r\n");
            set_text(control(hwnd, TEXT), &text);
            set_path(hwnd, Some(path));
            show_state(hwnd, &idle_status());
        }
        Err(e) if e.kind() == ErrorKind::InvalidData => {
            error(hwnd, &format!("Can't open {}: it isn't UTF-8 text. Save it as UTF-8 and try again.", path.display()))
        }
        Err(e) => error(hwnd, &format!("Can't open {}: {e}", path.display())),
    }
}

/// Returns whether the script is saved now.
fn save(hwnd: HWND, ask_where: bool) -> bool {
    let known = if ask_where { None } else { PATH.with_borrow(|p| p.clone()) };
    let Some(path) = known.or_else(|| pick_file(hwnd, true)) else {
        return false;
    };
    match std::fs::write(&path, get_text(control(hwnd, TEXT))) {
        Ok(()) => {
            unsafe { SendMessageW(control(hwnd, TEXT), EM_SETMODIFY, 0, 0) };
            set_text(control(hwnd, STATUS), &format!("Saved {}", path.file_name().unwrap_or_default().display()));
            set_path(hwnd, Some(path));
            true
        }
        Err(e) => {
            error(hwnd, &format!("Can't save {}: {e}", path.display()));
            false
        }
    }
}

fn pick_file(hwnd: HWND, saving: bool) -> Option<PathBuf> {
    let mut buffer = [0u16; 1024];
    if let Some(path) = PATH.with_borrow(|p| p.clone()).filter(|_| saving) {
        let name: Vec<u16> = path.as_os_str().encode_wide().collect();
        // Leaves room for the 0 at the end.
        if name.len() < buffer.len() {
            buffer[..name.len()].copy_from_slice(&name);
        }
    }
    unsafe {
        let mut dialog = OPENFILENAMEW {
            lStructSize: size_of::<OPENFILENAMEW>() as u32,
            hwndOwner: hwnd,
            lpstrFilter: w!("Rekey scripts (*.rekey)\0*.rekey\0All files\0*.*\0"),
            lpstrFile: buffer.as_mut_ptr(),
            nMaxFile: buffer.len() as u32,
            lpstrDefExt: w!("rekey"),
            Flags: OFN_FILEMUSTEXIST | OFN_OVERWRITEPROMPT | OFN_HIDEREADONLY,
            ..std::mem::zeroed()
        };
        let ok = if saving { GetSaveFileNameW(&mut dialog) } else { GetOpenFileNameW(&mut dialog) };
        if ok == 0 {
            return None;
        }
    }
    let len = buffer.iter().position(|&c| c == 0)?;
    Some(OsString::from_wide(&buffer[..len]).into())
}

fn is_unsaved(hwnd: HWND) -> bool {
    let text = control(hwnd, TEXT);
    unsafe { SendMessageW(text, EM_GETMODIFY, 0, 0) != 0 && GetWindowTextLengthW(text) > 0 }
}

fn ask(hwnd: HWND, question: PCWSTR, buttons: MESSAGEBOX_STYLE) -> MESSAGEBOX_RESULT {
    unsafe { MessageBoxW(hwnd, question, w!("rekey"), buttons | MB_ICONWARNING | MB_SETFOREGROUND) }
}

fn can_discard(hwnd: HWND) -> bool {
    if !is_unsaved(hwnd) {
        return true;
    }
    restore(hwnd);
    match ask(hwnd, w!("Save changes to this script?"), MB_YESNOCANCEL) {
        IDYES => save(hwnd, false),
        IDNO => true,
        _ => false,
    }
}

fn can_close(hwnd: HWND) -> bool {
    if is_recording() {
        // Puts the recording in the window, so it counts as unsaved.
        toggle_record(hwnd);
    }
    can_discard(hwnd)
}

fn open_docs(hwnd: HWND) {
    let result = unsafe { ShellExecuteW(hwnd, w!("open"), DOCS_URL, null(), null(), SW_SHOWNORMAL) };
    // Up to 32 is an error code.
    if result as usize <= 32 {
        error(
            hwnd,
            "Can't open the browser. The documentation is at https://github.com/ilyren/rekey/blob/main/DOCS.md",
        );
    }
}

fn play_sound(hwnd: HWND, sound: Sound) {
    if is_auto() || !is_checked(hwnd, SOUNDS) {
        return;
    }
    // Beep waits until the tone ends, which would hold up the hooks. Without a thread there is just no sound.
    _ = thread::Builder::new().spawn(|| sound.iter().for_each(|&(pitch, ms)| _ = unsafe { Beep(pitch, ms) }));
}

fn print_error(message: &str) {
    // Fails if nobody reads our stderr, and then there is nowhere left to report it.
    let _ = writeln!(std::io::stderr(), "{message}");
}

fn error(hwnd: HWND, message: &str) {
    FAILED.store(true, Ordering::Relaxed);
    if is_auto() {
        return print_error(message);
    }
    unsafe { MessageBoxW(hwnd, wide(message).as_ptr(), w!("rekey"), MB_OK | MB_ICONERROR | MB_SETFOREGROUND) };
}

/// Shows the error, with the line it names selected in the editor.
fn script_error(hwnd: HWND, message: &str) {
    if let Some(line) = script::error_line(message).filter(|_| !is_auto()) {
        restore(hwnd);
        let text = control(hwnd, TEXT);
        unsafe {
            let start = SendMessageW(text, EM_LINEINDEX, line - 1, 0);
            if start >= 0 {
                let len = SendMessageW(text, EM_LINELENGTH, start as WPARAM, 0);
                SendMessageW(text, EM_SETSEL, start as WPARAM, start + len);
                SendMessageW(text, EM_SCROLLCARET, 0, 0);
            }
        }
    }
    error(hwnd, message);
}

fn set_path(hwnd: HWND, path: Option<PathBuf>) {
    PATH.set(path);
    show_title(hwnd);
}

/// The taskbar shows the title while the window is minimized, so the state comes first.
fn show_title(hwnd: HWND) {
    let state = match (is_recording(), is_playing()) {
        (true, _) => "Recording - ",
        (_, true) => "Playing - ",
        _ => "",
    };
    let name = PATH.with_borrow(|p| p.as_ref()?.file_name().map(|name| name.display().to_string()));
    let name = match (is_unsaved(hwnd), name) {
        (true, name) => format!("*{} - ", name.as_deref().unwrap_or("Untitled")),
        (false, Some(name)) => format!("{name} - "),
        (false, None) => String::new(),
    };
    let title = format!("{state}{name}rekey");
    if get_text(hwnd) != title {
        set_text(hwnd, &title);
    }
}

fn text_changed(hwnd: HWND) {
    UNTOUCHED_RECORDING.set(false);
    show_title(hwnd);
    // "Saved" and the like are no longer true.
    let (status, idle) = (control(hwnd, STATUS), idle_status());
    if !is_recording() && !is_playing() && get_text(status) != idle {
        set_text(status, &idle);
    }
}

fn show_line(hwnd: HWND) {
    // -1 asks for the line of the cursor.
    let line = unsafe { SendMessageW(control(hwnd, TEXT), EM_LINEFROMCHAR, usize::MAX, 0) } + 1;
    if SHOWN_LINE.replace(line) != line {
        set_text(control(hwnd, LINE), &format!("Line {line}"));
    }
}

fn show_state(hwnd: HWND, status: &str) {
    let (recording, playing) = (is_recording(), is_playing());
    let (record_key, stop_key) = key_labels();
    set_text(control(hwnd, RECORD), &format!("{} ({record_key})", if recording { "Stop" } else { "Record" }));
    set_text(control(hwnd, PLAY), &format!("{} ({stop_key})", if playing { "Stop" } else { "Play" }));
    set_text(control(hwnd, STATUS), status);
    show_title(hwnd);
    let idle = !recording && !playing;
    for (id, enabled) in [
        (RECORD, !playing),
        (PLAY, !recording),
        (OPEN, idle),
        (SAVE, idle),
        (SAVE_AS, idle),
        (FPS, idle),
        (EXACT, idle),
        (RELATIVE, idle),
        (TEXT, idle),
    ] {
        unsafe { EnableWindow(control(hwnd, id), enabled.into()) };
    }
}

fn focus_control(hwnd: HWND) {
    let candidates = [LAST_FOCUS.get(), control(hwnd, TEXT), control(hwnd, RECORD), control(hwnd, PLAY)];
    if let Some(target) = candidates.into_iter().find(|&c| unsafe { IsWindowEnabled(c) } != 0) {
        unsafe { SetFocus(target) };
    }
}

/// Brings the window back, ready to edit.
fn restore(hwnd: HWND) {
    LAST_FOCUS.set(null_mut());
    unsafe {
        if IsIconic(hwnd) != 0 {
            ShowWindow(hwnd, SW_RESTORE);
        }
        SetForegroundWindow(hwnd);
    }
    focus_control(hwnd);
}

fn create_controls(hwnd: HWND) {
    let edit = WS_TABSTOP | ES_AUTOHSCROLL as u32;
    let editor = edit | WS_VSCROLL | WS_HSCROLL | (ES_MULTILINE | ES_AUTOVSCROLL | ES_WANTRETURN) as u32;
    let label = SS_CENTERIMAGE | SS_NOPREFIX;
    let controls: [(i32, PCWSTR, PCWSTR, u32); 16] = [
        (RECORD, w!("BUTTON"), w!(""), WS_TABSTOP),
        (PLAY, w!("BUTTON"), w!(""), WS_TABSTOP),
        (OPEN, w!("BUTTON"), w!("&Open"), WS_TABSTOP),
        (SAVE, w!("BUTTON"), w!("&Save"), WS_TABSTOP),
        (SAVE_AS, w!("BUTTON"), w!("Save &as"), WS_TABSTOP),
        (HELP, w!("BUTTON"), w!("&Help"), WS_TABSTOP),
        (SOUNDS, w!("BUTTON"), w!("So&unds"), WS_TABSTOP | BS_AUTOCHECKBOX as u32),
        (OPTIONS_LABEL, w!("STATIC"), w!("Recording:"), label),
        (FPS_LABEL, w!("STATIC"), w!("&Mouse moves/sec"), SS_CENTERIMAGE | SS_NOTIFY),
        (FPS, w!("EDIT"), w!(""), edit | ES_NUMBER as u32),
        (EXACT, w!("BUTTON"), w!("E&xact timing"), WS_TABSTOP | BS_AUTOCHECKBOX as u32),
        (RELATIVE, w!("BUTTON"), w!("&Relative mouse (games)"), WS_TABSTOP | BS_AUTOCHECKBOX as u32),
        // Has no size. Screen readers name the editor after the label before it.
        (TEXT_LABEL, w!("STATIC"), w!("Script"), label),
        (TEXT, w!("EDIT"), w!(""), editor),
        (STATUS, w!("STATIC"), w!(""), label),
        (LINE, w!("STATIC"), w!(""), label | SS_RIGHT),
    ];
    for (id, class, text, style) in controls {
        let border = if id == FPS || id == TEXT { WS_EX_CLIENTEDGE } else { 0 };
        let style = WS_CHILD | WS_VISIBLE | style;
        unsafe {
            CreateWindowExW(border, class, text, style, 0, 0, 0, 0, hwnd, id as usize as HMENU, null_mut(), null())
        };
    }
    unsafe {
        SendMessageW(control(hwnd, TEXT), EM_SETLIMITTEXT, 0x7FFF_FFFE, 0);
        SendMessageW(control(hwnd, FPS), EM_SETLIMITTEXT, 4, 0);
        SendMessageW(control(hwnd, SOUNDS), BM_SETCHECK, BST_CHECKED as WPARAM, 0);
    }
    set_text(control(hwnd, FPS), &DEFAULT_FPS.to_string());
    add_tooltips(hwnd);
    show_state(hwnd, &idle_status());
}

fn add_tooltips(hwnd: HWND) {
    let moves = "How many mouse moves a recording keeps. Fewer make a shorter script, more a smoother path.";
    let tips = [
        (FPS_LABEL, moves),
        (FPS, moves),
        (
            EXACT,
            "Records every event with its exact timing, without cleaning up. For drawing, or when every millisecond counts.",
        ),
        (RELATIVE, "Records how far the mouse moves, not where it is. For games that lock the cursor."),
        (
            SOUNDS,
            "A high tone when recording or playing starts, a low one when it ends, and two low ones if a key can't be used now.",
        ),
    ];
    unsafe {
        let style = WS_POPUP | TTS_ALWAYSTIP | TTS_NOPREFIX;
        let tooltip = CreateWindowExW(
            WS_EX_TOPMOST,
            TOOLTIPS_CLASSW,
            null(),
            style,
            0,
            0,
            0,
            0,
            hwnd,
            null_mut(),
            null_mut(),
            null(),
        );
        TOOLTIP.set(tooltip);
        // A width also turns on line breaks.
        SendMessageW(tooltip, TTM_SETMAXTIPWIDTH, 0, (320 * scaled_dpi(hwnd) / 96) as LPARAM);
        SendMessageW(tooltip, TTM_SETDELAYTIME, TTDT_AUTOPOP as WPARAM, 15_000);
        for (id, text) in tips {
            let mut text = wide(text);
            let tool = TTTOOLINFOW {
                cbSize: size_of::<TTTOOLINFOW>() as u32,
                uFlags: TTF_IDISHWND | TTF_SUBCLASS,
                hwnd,
                uId: control(hwnd, id) as usize,
                lpszText: text.as_mut_ptr(),
                ..std::mem::zeroed()
            };
            SendMessageW(tooltip, TTM_ADDTOOLW, 0, &raw const tool as LPARAM);
        }
    }
}

/// Reads a number from the settings of the user. Missing until the setting is changed for the first time.
fn user_setting(key: PCWSTR, name: PCWSTR) -> Option<u32> {
    let (mut value, mut size) = (0u32, size_of::<u32>() as u32);
    let data = (&raw mut value).cast();
    let result = unsafe { RegGetValueW(HKEY_CURRENT_USER, key, name, RRF_RT_REG_DWORD, null_mut(), data, &mut size) };
    (result == ERROR_SUCCESS).then_some(value)
}

/// Whether to draw in dark colors. Contrast themes bring their own colors, which have to win.
fn wants_dark() -> bool {
    let key = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize");
    let mut contrast = HIGHCONTRASTW { cbSize: size_of::<HIGHCONTRASTW>() as u32, ..Default::default() };
    unsafe { SystemParametersInfoW(SPI_GETHIGHCONTRAST, contrast.cbSize, (&raw mut contrast).cast(), 0) };
    contrast.dwFlags & HCF_HIGHCONTRASTON == 0 && user_setting(key, w!("AppsUseLightTheme")) == Some(0)
}

/// Follows the app mode of Windows, also when it changes while the window is open.
fn update_theme(hwnd: HWND) {
    let dark = wants_dark();
    if DARK.replace(dark) == dark {
        return;
    }
    let title_bar = BOOL::from(dark);
    unsafe {
        // Older versions of Windows 10 don't know this, and then only the title bar stays light.
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE as u32,
            (&raw const title_bar).cast(),
            size_of::<BOOL>() as u32,
        );
        // Windows' own dark styles for buttons and scroll bars. The names aren't documented. Null is the default style.
        let style = |name: PCWSTR| if dark { name } else { null() };
        for id in RECORD..=STATUS {
            let name = if id == FPS { w!("DarkMode_CFD") } else { w!("DarkMode_Explorer") };
            SetWindowTheme(control(hwnd, id), style(name), null());
        }
        SetWindowTheme(TOOLTIP.get(), style(w!("DarkMode_Explorer")), null());
        RedrawWindow(hwnd, null(), null_mut(), RDW_ERASE | RDW_FRAME | RDW_INVALIDATE | RDW_ALLCHILDREN);
    }
}

fn fill(hdc: HDC, rect: &RECT, color: COLORREF) {
    unsafe {
        SetDCBrushColor(hdc, color);
        FillRect(hdc, rect, GetStockObject(DC_BRUSH) as HBRUSH);
    }
}

/// Checkboxes always write their label in black, so in dark mode it has to be drawn here.
fn draw_dark_checkbox(draw: &NMCUSTOMDRAW) -> u32 {
    let checkbox = draw.hdr.hwndFrom;
    let has = |state| draw.uItemState & state != 0;
    unsafe {
        let theme = OpenThemeData(checkbox, w!("Button"));
        if draw.dwDrawStage != CDDS_PREPAINT || theme == 0 {
            if theme != 0 {
                CloseThemeData(theme);
            }
            return CDRF_DODEFAULT;
        }
        // The states are in this order for both boxes: normal, hot, pressed, disabled.
        let checked = SendMessageW(checkbox, BM_GETCHECK, 0, 0) == BST_CHECKED as LRESULT;
        let state = if checked { CBS_CHECKEDNORMAL } else { CBS_UNCHECKEDNORMAL }
            + match () {
                _ if has(CDIS_DISABLED) => 3,
                _ if has(CDIS_SELECTED) => 2,
                _ if has(CDIS_HOT) => 1,
                _ => 0,
            };
        let mut size: SIZE = std::mem::zeroed();
        GetThemePartSize(theme, draw.hdc, BP_CHECKBOX, state, null(), TS_DRAW, &mut size);
        let RECT { left, top, bottom, .. } = draw.rc;
        let y = top + (bottom - top - size.cy) / 2;
        let glyph = RECT { left, top: y, right: left + size.cx, bottom: y + size.cy };
        fill(draw.hdc, &draw.rc, DARK_WINDOW);
        DrawThemeBackground(theme, draw.hdc, BP_CHECKBOX, state, &glyph, null());
        CloseThemeData(theme);

        // Windows hides underlines and focus frames until the keyboard is used.
        let hidden = SendMessageW(checkbox, WM_QUERYUISTATE, 0, 0) as u32;
        let format = DT_SINGLELINE | DT_VCENTER | if hidden & UISF_HIDEACCEL != 0 { DT_HIDEPREFIX } else { 0 };
        let label = wide(&get_text(checkbox));
        let old_font = SelectObject(draw.hdc, SendMessageW(checkbox, WM_GETFONT, 0, 0) as HGDIOBJ);
        SetBkMode(draw.hdc, TRANSPARENT as i32);
        SetTextColor(draw.hdc, if has(CDIS_DISABLED) { DARK_DISABLED_TEXT } else { DARK_TEXT });
        let mut text = RECT { left: glyph.right + size.cx / 3, ..draw.rc };
        DrawTextW(draw.hdc, label.as_ptr(), -1, &mut text, format);
        if has(CDIS_FOCUS) && hidden & UISF_HIDEFOCUS == 0 {
            DrawTextW(draw.hdc, label.as_ptr(), -1, &mut text, format | DT_CALCRECT);
            let height = text.bottom - text.top;
            let y = top + (bottom - top - height) / 2;
            let frame = RECT { left: text.left - 2, top: y, right: text.right + 2, bottom: y + height };
            SetBkColor(draw.hdc, DARK_WINDOW);
            DrawFocusRect(draw.hdc, &frame);
        }
        SelectObject(draw.hdc, old_font);
    }
    CDRF_SKIPDEFAULT
}

/// The "Text size" setting of Windows, from 100 to 225. Changes apply at the next start.
fn text_percent() -> i32 {
    static PERCENT: OnceLock<i32> = OnceLock::new();
    *PERCENT.get_or_init(|| unsafe {
        let percent = user_setting(w!("Software\\Microsoft\\Accessibility"), w!("TextScaleFactor")).unwrap_or(100);
        // The window still has to fit the screen.
        let fits = GetSystemMetrics(SM_CXSCREEN) * 96 / GetDpiForSystem() as i32 * 100 / MIN_WIDTH;
        (percent.clamp(100, 225) as i32).min(fits).max(100)
    })
}

/// Everything in the window grows with the text, so it still fits its control.
fn scaled_dpi(hwnd: HWND) -> i32 {
    unsafe { GetDpiForWindow(hwnd) as i32 * text_percent() / 100 }
}

fn layout(hwnd: HWND) {
    unsafe {
        let dpi = scaled_dpi(hwnd);
        let mut client: RECT = std::mem::zeroed();
        GetClientRect(hwnd, &mut client);
        let (w, h) = (client.right * 96 / dpi, client.bottom * 96 / dpi);
        for (id, x, y, width, height) in [
            (RECORD, 12, 12, 100, 30),
            (PLAY, 118, 12, 100, 30),
            (OPEN, 236, 12, 70, 30),
            (SAVE, 312, 12, 70, 30),
            (SAVE_AS, 388, 12, 70, 30),
            (HELP, 476, 12, 56, 30),
            (SOUNDS, 546, 12, 66, 30),
            (OPTIONS_LABEL, 12, 50, 62, 24),
            (FPS_LABEL, 78, 50, 100, 24),
            (FPS, 180, 50, 40, 24),
            (EXACT, 238, 50, 110, 24),
            (RELATIVE, 356, 50, 190, 24),
            (TEXT, 12, 84, w - 24, h - 120),
            (STATUS, 12, h - 30, w - 124, 24),
            (LINE, w - 102, h - 30, 90, 24),
        ] {
            let s = |v: i32| v * dpi / 96;
            MoveWindow(control(hwnd, id), s(x), s(y), s(width), s(height), 1);
        }
    }
}

fn set_fonts(hwnd: HWND) {
    unsafe {
        let dpi = scaled_dpi(hwnd);
        let font = |px: i32, face: PCWSTR| {
            CreateFontW(
                -px * dpi / 96,
                0,
                0,
                0,
                FW_NORMAL as i32,
                0,
                0,
                0,
                DEFAULT_CHARSET as _,
                0,
                0,
                CLEARTYPE_QUALITY as _,
                0,
                face,
            )
        };
        let old = [RECORD, TEXT].map(|id| SendMessageW(control(hwnd, id), WM_GETFONT, 0, 0));
        let (ui, mono) = (font(12, w!("Segoe UI")), font(14, w!("Consolas")));
        for id in RECORD..=STATUS {
            let font = if id == TEXT { mono } else { ui };
            SendMessageW(control(hwnd, id), WM_SETFONT, font as WPARAM, 1);
        }
        old.iter().for_each(|&font| _ = DeleteObject(font as HGDIOBJ));
    }
}

fn is_checked(hwnd: HWND, id: i32) -> bool {
    unsafe { SendMessageW(control(hwnd, id), BM_GETCHECK, 0, 0) == BST_CHECKED as LRESULT }
}

fn control(hwnd: HWND, id: i32) -> HWND {
    unsafe { GetDlgItem(hwnd, id) }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

fn set_text(hwnd: HWND, text: &str) {
    unsafe { SetWindowTextW(hwnd, wide(text).as_ptr()) };
}

fn get_text(hwnd: HWND) -> String {
    unsafe {
        let mut buffer = vec![0u16; GetWindowTextLengthW(hwnd) as usize + 1];
        let len = GetWindowTextW(hwnd, buffer.as_mut_ptr(), buffer.len() as i32);
        String::from_utf16_lossy(&buffer[..len as usize])
    }
}
