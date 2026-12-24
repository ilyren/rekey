//! The window and its messages.

mod controls;
mod document;
mod session;
mod theme;

use crate::keys;
use crate::options;
use crate::script;
use controls::*;
use document::{can_close, can_discard, is_unsaved, load, save, text_changed};
use session::{is_playing, is_recording, toggle_play, toggle_record};
use std::ffi::OsString;
use std::io::{Error, Write};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, Ordering};
use theme::update_theme;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Controls::*;
use windows_sys::Win32::UI::HiDpi::*;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::*;
use windows_sys::core::PCWSTR;
use windows_sys::w;

const WM_PLAY_DONE: u32 = WM_APP;
const DOCS_URL: &str = "https://github.com/ilyren/rekey/blob/main/DOCS.md";

/// Set by `--play`: play right away, take commands from stdin, print errors, and quit when done.
static AUTO: AtomicBool = AtomicBool::new(false);
static FAILED: AtomicBool = AtomicBool::new(false);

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
    keys::CONTROL_KEYS.get_or_init(|| options.keys);
    let hwnd = match create_window() {
        Ok(hwnd) => hwnd,
        Err(e) => {
            error(null_mut(), &e);
            return 1;
        }
    };
    unsafe { ShowWindow(hwnd, if is_auto() { SW_SHOWMINNOACTIVE } else { SW_SHOWNORMAL }) };
    // With --play there is nothing to record, and playing takes the stop key itself.
    if !is_auto() {
        take_control_keys(hwnd);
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
    handle_messages(hwnd);
    session::quit();
    (is_auto() && FAILED.load(Ordering::Relaxed)).into()
}

fn create_window() -> Result<HWND, String> {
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
            return Err(format!("Can't create the window: {}", Error::last_os_error()));
        }
        Ok(hwnd)
    }
}

/// Without them the window still works, so a key that is taken is only reported.
fn take_control_keys(hwnd: HWND) {
    let (record_key, stop_key) = key_labels();
    let can_record = session::take_record_key(hwnd);
    match (can_record, session::take_stop_key(hwnd)) {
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

/// Returns when the window has closed.
fn handle_messages(hwnd: HWND) {
    unsafe {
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
}

/// The names of the record and stop keys, as the window shows them.
fn key_labels() -> (String, String) {
    let keys = keys::control_keys();
    (keys::key_name(keys.record).to_uppercase(), keys::key_name(keys.stop).to_uppercase())
}

fn idle_status() -> String {
    let (record, stop) = key_labels();
    format!("Ready. {record} records, {stop} plays, from any window.")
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
            WM_ERASEBKGND | WM_CTLCOLOREDIT | WM_CTLCOLORSTATIC | WM_CTLCOLORBTN | WM_NOTIFY => {
                return theme::paint(hwnd, msg, wparam, lparam)
                    .unwrap_or_else(|| DefWindowProcW(hwnd, msg, wparam, lparam));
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
            WM_HOTKEY if IsWindowEnabled(hwnd) != 0 => command(hwnd, session::hotkey_control(wparam)),
            WM_COMMAND => match ((wparam & 0xFFFF) as i32, (wparam >> 16) as u32) {
                (TEXT, EN_CHANGE) => text_changed(hwnd),
                // 1 means a keyboard shortcut.
                (id, BN_CLICKED | 1) => command(hwnd, id),
                _ => {}
            },
            WM_ACTIVATE => {
                if (wparam & 0xFFFF) as u32 == WA_INACTIVE {
                    remember_focus(hwnd);
                }
                return DefWindowProcW(hwnd, msg, wparam, lparam);
            }
            WM_SETFOCUS => focus_control(hwnd),
            WM_INPUT => {
                session::record_raw_move(lparam);
                return DefWindowProcW(hwnd, msg, wparam, lparam);
            }
            WM_PLAY_DONE => session::play_done(hwnd),
            WM_CLOSE => {
                session::stop_playing();
                if can_close(hwnd) {
                    DestroyWindow(hwnd);
                }
            }
            // Signing out doesn't send WM_CLOSE. Disabled means that a dialog is already open.
            WM_QUERYENDSESSION => {
                session::stop_playing();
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
            if let Some(path) = document::pick_file(hwnd, false) {
                load(hwnd, path);
            }
        }
        SAVE => _ = save(hwnd, false),
        SAVE_AS => _ = save(hwnd, true),
        HELP => open_docs(hwnd),
        _ => {}
    }
}

fn open_docs(hwnd: HWND) {
    let result = unsafe { ShellExecuteW(hwnd, w!("open"), wide(DOCS_URL).as_ptr(), null(), null(), SW_SHOWNORMAL) };
    // Up to 32 is an error code.
    if result as usize <= 32 {
        error(hwnd, &format!("Can't open the browser. The documentation is at {DOCS_URL}"));
    }
}

fn ask(hwnd: HWND, question: PCWSTR, buttons: MESSAGEBOX_STYLE) -> MESSAGEBOX_RESULT {
    unsafe { MessageBoxW(hwnd, question, w!("rekey"), buttons | MB_ICONWARNING | MB_SETFOREGROUND) }
}

fn print_error(message: &str) {
    // Fails if nobody reads our stderr, and then there is nowhere left to report it.
    _ = writeln!(std::io::stderr(), "{message}");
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
        select_line(hwnd, line);
    }
    error(hwnd, message);
}
