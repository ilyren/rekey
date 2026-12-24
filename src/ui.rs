//! The window, the global hotkeys and the recording hooks.

use crate::input;
use crate::player::{self, Action, Event, Player};
use crate::recorder::Recorder;
use crate::script::{self, EXT, Key};
use crate::triggers::{Reaction, Triggers};
use std::cell::{Cell, RefCell};
use std::ffi::OsString;
use std::io::{Error, Write};
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::SystemServices::{SS_CENTERIMAGE, SS_NOPREFIX};
use windows_sys::Win32::UI::Controls::Dialogs::*;
use windows_sys::Win32::UI::Controls::*;
use windows_sys::Win32::UI::HiDpi::*;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::Input::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;
use windows_sys::{core::PCWSTR, w};

// Control ids. 1 and 2 are reserved for OK and Cancel.
const RECORD: i32 = 10;
const PLAY: i32 = 11;
const OPEN: i32 = 12;
const SAVE: i32 = 13;
const FPS_LABEL: i32 = 14;
const FPS: i32 = 15;
const TEXT: i32 = 16;
const EXACT: i32 = 17;
const RELATIVE: i32 = 18;
const STATUS: i32 = 19;

const WM_PLAY_DONE: u32 = WM_APP;
const IDLE: &str = "Ready. F9 records, F10 plays, from any window.";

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
    static PATH: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
}

/// Returns the exit code.
pub fn run() -> i32 {
    let mut path = None;
    for arg in std::env::args_os().skip(1) {
        if arg == "--play" {
            AUTO.store(true, Ordering::Relaxed);
        } else {
            path = Some(PathBuf::from(arg));
        }
    }
    unsafe {
        let icc =
            INITCOMMONCONTROLSEX { dwSize: size_of::<INITCOMMONCONTROLSEX>() as u32, dwICC: ICC_STANDARD_CLASSES };
        InitCommonControlsEx(&icc);

        let class = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: GetModuleHandleW(null()),
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            hbrBackground: (COLOR_BTNFACE + 1) as usize as HBRUSH,
            lpszClassName: w!("rekey"),
            ..std::mem::zeroed()
        };
        RegisterClassW(&class);
        let dpi = GetDpiForSystem() as i32;
        let hwnd = CreateWindowExW(
            0,
            class.lpszClassName,
            w!("rekey"),
            WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            600 * dpi / 96,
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
        // With --play there is nothing to record, and playing takes F10 itself.
        if !is_auto() {
            if RegisterHotKey(hwnd, RECORD, MOD_NOREPEAT, VK_F9.into()) == 0 {
                error(hwnd, &format!("The F9 hotkey won't work: {}", Error::last_os_error()));
            }
            if let Err(e) = take_stop_key(hwnd) {
                error(hwnd, &e);
            }
        }
        if let Some(path) = path {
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

        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            // A multiline edit control closes its parent window on Esc.
            if msg.message == WM_KEYDOWN && msg.wParam == VK_ESCAPE as usize {
                continue;
            }
            if IsDialogMessageW(hwnd, &msg) == 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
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

/// F10 has to be able to stop every script, so nothing plays without it.
fn take_stop_key(hwnd: HWND) -> Result<(), String> {
    if !HAS_STOP_KEY.load(Ordering::Relaxed) {
        if unsafe { RegisterHotKey(hwnd, PLAY, MOD_NOREPEAT, VK_F10.into()) } == 0 {
            let e = Error::last_os_error();
            return Err(format!("Can't play scripts without F10 to stop them. Is another rekey open? {e}"));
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
            }
            WM_SIZE => layout(hwnd),
            WM_DPICHANGED => {
                set_fonts(hwnd);
                let r = &*(lparam as *const RECT);
                let flags = SWP_NOZORDER | SWP_NOACTIVATE;
                SetWindowPos(hwnd, null_mut(), r.left, r.top, r.right - r.left, r.bottom - r.top, flags);
            }
            WM_GETMINMAXINFO => {
                let info = &mut *(lparam as *mut MINMAXINFO);
                let dpi = GetDpiForWindow(hwnd) as i32;
                info.ptMinTrackSize = POINT { x: 560 * dpi / 96, y: 260 * dpi / 96 };
            }
            // Disabled means a message box or file dialog is open.
            WM_HOTKEY if IsWindowEnabled(hwnd) != 0 => command(hwnd, wparam as i32),
            WM_COMMAND if (wparam >> 16) as u32 == BN_CLICKED => command(hwnd, (wparam & 0xFFFF) as i32),
            WM_INPUT => {
                record_raw_move(lparam);
                return DefWindowProcW(hwnd, msg, wparam, lparam);
            }
            WM_PLAY_DONE => {
                stop_listening();
                let result = PLAYING.take().map(|thread| thread.join());
                show_state(hwnd, IDLE);
                if !is_auto() {
                    restore(hwnd);
                }
                if let Some(Ok(Err(e))) = result {
                    error(hwnd, &e);
                }
                if is_auto() {
                    PostQuitMessage(0);
                }
            }
            WM_CLOSE => {
                STOP.store(true, Ordering::Relaxed);
                if can_discard(hwnd) {
                    DestroyWindow(hwnd);
                }
            }
            WM_DESTROY => PostQuitMessage(0),
            _ => return DefWindowProcW(hwnd, msg, wparam, lparam),
        }
        0
    }
}

fn command(hwnd: HWND, id: i32) {
    match id {
        RECORD => toggle_record(hwnd),
        PLAY => toggle_play(hwnd),
        OPEN if can_discard(hwnd) => {
            if let Some(path) = pick_file(hwnd, false) {
                load(hwnd, path);
            }
        }
        SAVE => save(hwnd),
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
    if is_playing() || is_auto() {
        return;
    }
    if let Some(recording) = RECORDING.take() {
        unhook(&recording.hooks);
        // Fails harmlessly if relative recording was off.
        watch_raw_mouse(hwnd, false);
        let text = recording.recorder.finish(is_checked(hwnd, EXACT));
        if text.is_empty() {
            show_state(hwnd, "Nothing was recorded.");
        } else {
            let text = wide(&text.replace('\n', "\r\n"));
            unsafe {
                // Replacing the selection, unlike setting the text, lets Ctrl+Z bring the old script back.
                SendMessageW(control(hwnd, TEXT), EM_SETSEL, 0, -1);
                SendMessageW(control(hwnd, TEXT), EM_REPLACESEL, 1, text.as_ptr() as LPARAM);
            }
            // A new recording must not silently save over the previous file.
            set_path(hwnd, None);
            show_state(hwnd, "Recorded. F10 plays it back.");
        }
        restore(hwnd);
        return;
    }

    let Ok(fps) = get_text(control(hwnd, FPS)).parse() else {
        return error(hwnd, "Mouse moves per second must be a number.");
    };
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
    show_state(hwnd, "Recording. Press F9 to stop.");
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
        return;
    }
    if is_playing() {
        STOP.store(true, Ordering::Relaxed);
        return;
    }
    let script = match script::parse(&get_text(control(hwnd, TEXT))) {
        Ok(script) => script,
        Err(e) => return error(hwnd, &e),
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
    show_state(hwnd, "Playing. Press F10 to stop.");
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
            if vk != VK_F9 && vk != VK_F10 {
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
        }
        Err(e) => error(hwnd, &format!("Can't open {}: {e}", path.display())),
    }
}

fn save(hwnd: HWND) {
    let Some(path) = PATH.with_borrow(|p| p.clone()).or_else(|| pick_file(hwnd, true)) else {
        return;
    };
    match std::fs::write(&path, get_text(control(hwnd, TEXT))) {
        Ok(()) => {
            unsafe { SendMessageW(control(hwnd, TEXT), EM_SETMODIFY, 0, 0) };
            set_text(control(hwnd, STATUS), &format!("Saved {}", path.display()));
            set_path(hwnd, Some(path));
        }
        Err(e) => error(hwnd, &format!("Can't save {}: {e}", path.display())),
    }
}

fn pick_file(hwnd: HWND, saving: bool) -> Option<PathBuf> {
    let mut buffer = [0u16; 1024];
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

fn can_discard(hwnd: HWND) -> bool {
    unsafe {
        let text = control(hwnd, TEXT);
        SendMessageW(text, EM_GETMODIFY, 0, 0) == 0
            || GetWindowTextLengthW(text) == 0
            || MessageBoxW(hwnd, w!("Discard unsaved changes?"), w!("rekey"), MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2)
                == IDYES
    }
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

fn set_path(hwnd: HWND, path: Option<PathBuf>) {
    let title = match path.as_ref().and_then(|p| p.file_name()) {
        Some(name) => format!("{} - rekey", name.display()),
        None => "rekey".to_string(),
    };
    set_text(hwnd, &title);
    PATH.set(path);
}

fn show_state(hwnd: HWND, status: &str) {
    let (recording, playing) = (is_recording(), is_playing());
    set_text(control(hwnd, RECORD), if recording { "Stop (F9)" } else { "Record (F9)" });
    set_text(control(hwnd, PLAY), if playing { "Stop (F10)" } else { "Play (F10)" });
    set_text(control(hwnd, STATUS), status);
    let idle = !recording && !playing;
    for (id, enabled) in [
        (RECORD, !playing),
        (PLAY, !recording),
        (OPEN, idle),
        (SAVE, idle),
        (FPS, idle),
        (EXACT, idle),
        (RELATIVE, idle),
        (TEXT, idle),
    ] {
        unsafe { EnableWindow(control(hwnd, id), enabled.into()) };
    }
}

fn restore(hwnd: HWND) {
    unsafe {
        if IsIconic(hwnd) != 0 {
            ShowWindow(hwnd, SW_RESTORE);
        }
        SetForegroundWindow(hwnd);
    }
}

fn create_controls(hwnd: HWND) {
    let edit = WS_TABSTOP | ES_AUTOHSCROLL as u32;
    let editor = edit | WS_VSCROLL | WS_HSCROLL | (ES_MULTILINE | ES_AUTOVSCROLL | ES_WANTRETURN) as u32;
    let label = SS_CENTERIMAGE | SS_NOPREFIX;
    let controls: [(i32, PCWSTR, PCWSTR, u32); 10] = [
        (RECORD, w!("BUTTON"), w!("Record (F9)"), WS_TABSTOP),
        (PLAY, w!("BUTTON"), w!("Play (F10)"), WS_TABSTOP),
        (OPEN, w!("BUTTON"), w!("&Open"), WS_TABSTOP),
        (SAVE, w!("BUTTON"), w!("&Save"), WS_TABSTOP),
        (FPS_LABEL, w!("STATIC"), w!("Mouse moves/sec"), label),
        (FPS, w!("EDIT"), w!("30"), edit | ES_NUMBER as u32),
        (EXACT, w!("BUTTON"), w!("E&xact timing"), WS_TABSTOP | BS_AUTOCHECKBOX as u32),
        (RELATIVE, w!("BUTTON"), w!("&Relative mouse (games)"), WS_TABSTOP | BS_AUTOCHECKBOX as u32),
        (TEXT, w!("EDIT"), w!(""), editor),
        (STATUS, w!("STATIC"), w!(""), label),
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
    }
    show_state(hwnd, IDLE);
}

fn layout(hwnd: HWND) {
    unsafe {
        let dpi = GetDpiForWindow(hwnd) as i32;
        let mut client: RECT = std::mem::zeroed();
        GetClientRect(hwnd, &mut client);
        let (w, h) = (client.right * 96 / dpi, client.bottom * 96 / dpi);
        for (id, x, y, width, height) in [
            (RECORD, 12, 12, 100, 30),
            (PLAY, 118, 12, 100, 30),
            (OPEN, 236, 12, 70, 30),
            (SAVE, 312, 12, 70, 30),
            (FPS_LABEL, 12, 50, 100, 24),
            (FPS, 114, 50, 40, 24),
            (EXACT, 172, 50, 110, 24),
            (RELATIVE, 290, 50, 190, 24),
            (TEXT, 12, 84, w - 24, h - 120),
            (STATUS, 12, h - 30, w - 24, 24),
        ] {
            let s = |v: i32| v * dpi / 96;
            MoveWindow(control(hwnd, id), s(x), s(y), s(width), s(height), 1);
        }
    }
}

fn set_fonts(hwnd: HWND) {
    unsafe {
        let dpi = GetDpiForWindow(hwnd) as i32;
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
