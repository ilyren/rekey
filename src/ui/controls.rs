//! What is in the window, where it is, and what it shows.

use super::session::{is_playing, is_recording};
use super::{document, idle_status, key_labels, theme};
use std::cell::Cell;
use std::ptr::{null, null_mut};
use std::sync::OnceLock;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::SystemServices::{SS_CENTERIMAGE, SS_NOPREFIX, SS_NOTIFY, SS_RIGHT};
use windows_sys::Win32::UI::Controls::*;
use windows_sys::Win32::UI::HiDpi::*;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;
use windows_sys::core::PCWSTR;
use windows_sys::w;

// Control ids. 1 and 2 are reserved for OK and Cancel.
pub const RECORD: i32 = 10;
pub const PLAY: i32 = 11;
pub const OPEN: i32 = 12;
pub const SAVE: i32 = 13;
pub const SAVE_AS: i32 = 14;
pub const HELP: i32 = 15;
pub const SOUNDS: i32 = 16;
pub const OPTIONS_LABEL: i32 = 17;
pub const FPS_LABEL: i32 = 18;
pub const FPS: i32 = 19;
pub const TEXT: i32 = 20;
pub const EXACT: i32 = 21;
pub const RELATIVE: i32 = 22;
pub const TEXT_LABEL: i32 = 23;
pub const LINE: i32 = 24;
pub const STATUS: i32 = 25;

/// Smallest width of the window, at 96 DPI and normal text size.
pub const MIN_WIDTH: i32 = 640;
const DEFAULT_FPS: u64 = 30;
const MOVES_TIP: &str = "How many mouse moves a recording keeps. Fewer make a shorter script, more a smoother path.";

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Button,
    Checkbox,
    Label,
    Field,
}

/// When a control is enabled.
#[derive(Clone, Copy)]
pub enum Usable {
    Always,
    Idle,
    NotPlaying,
    NotRecording,
}

#[derive(Clone, Copy)]
pub struct Control {
    pub id: i32,
    pub kind: Kind,
    text: PCWSTR,
    /// Left, top, right and bottom at 96 DPI. Negative ones count from the right or bottom of the window.
    edges: [i32; 4],
    usable: Usable,
    /// In addition to that of its kind.
    style: u32,
    tip: &'static str,
}

/// In the order of the Tab key.
#[rustfmt::skip]
pub const CONTROLS: [Control; 16] = [
    Control { id: RECORD, kind: Kind::Button, text: w!(""), edges: [12, 12, 112, 42], usable: Usable::NotPlaying, style: 0, tip: "" },
    Control { id: PLAY, kind: Kind::Button, text: w!(""), edges: [118, 12, 218, 42], usable: Usable::NotRecording, style: 0, tip: "" },
    Control { id: OPEN, kind: Kind::Button, text: w!("&Open"), edges: [236, 12, 306, 42], usable: Usable::Idle, style: 0, tip: "" },
    Control { id: SAVE, kind: Kind::Button, text: w!("&Save"), edges: [312, 12, 382, 42], usable: Usable::Idle, style: 0, tip: "" },
    Control { id: SAVE_AS, kind: Kind::Button, text: w!("Save &as"), edges: [388, 12, 458, 42], usable: Usable::Idle, style: 0, tip: "" },
    Control { id: HELP, kind: Kind::Button, text: w!("&Help"), edges: [476, 12, 532, 42], usable: Usable::Always, style: 0, tip: "" },
    Control { id: SOUNDS, kind: Kind::Checkbox, text: w!("So&unds"), edges: [546, 12, 612, 42], usable: Usable::Always, style: 0, tip: "A high tone when recording or playing starts, a low one when it ends, and two low ones if a key can't be used now." },
    Control { id: OPTIONS_LABEL, kind: Kind::Label, text: w!("Recording:"), edges: [12, 50, 74, 74], usable: Usable::Always, style: SS_NOPREFIX, tip: "" },
    Control { id: FPS_LABEL, kind: Kind::Label, text: w!("&Mouse moves/sec"), edges: [78, 50, 178, 74], usable: Usable::Always, style: SS_NOTIFY, tip: MOVES_TIP },
    Control { id: FPS, kind: Kind::Field, text: w!(""), edges: [180, 50, 220, 74], usable: Usable::Idle, style: ES_NUMBER as u32, tip: MOVES_TIP },
    Control { id: EXACT, kind: Kind::Checkbox, text: w!("E&xact timing"), edges: [238, 50, 348, 74], usable: Usable::Idle, style: 0, tip: "Records every event with its exact timing, without cleaning up. For drawing, or when every millisecond counts." },
    Control { id: RELATIVE, kind: Kind::Checkbox, text: w!("&Relative mouse (games)"), edges: [356, 50, 546, 74], usable: Usable::Idle, style: 0, tip: "Records how far the mouse moves, not where it is. For games that lock the cursor." },
    // Has no size. Screen readers name the editor after the label before it.
    Control { id: TEXT_LABEL, kind: Kind::Label, text: w!("Script"), edges: [0, 0, 0, 0], usable: Usable::Always, style: SS_NOPREFIX, tip: "" },
    Control { id: TEXT, kind: Kind::Field, text: w!(""), edges: [12, 84, -12, -36], usable: Usable::Idle, style: WS_VSCROLL | WS_HSCROLL | (ES_MULTILINE | ES_AUTOVSCROLL | ES_WANTRETURN) as u32, tip: "" },
    Control { id: STATUS, kind: Kind::Label, text: w!(""), edges: [12, -30, -112, -6], usable: Usable::Always, style: SS_NOPREFIX, tip: "" },
    Control { id: LINE, kind: Kind::Label, text: w!(""), edges: [-102, -30, -12, -6], usable: Usable::Always, style: SS_NOPREFIX | SS_RIGHT, tip: "" },
];

thread_local! {
    /// The control to focus when the window becomes active again.
    static LAST_FOCUS: Cell<HWND> = const { Cell::new(null_mut()) };
    static TOOLTIP: Cell<HWND> = const { Cell::new(null_mut()) };
    static SHOWN_LINE: Cell<isize> = const { Cell::new(0) };
}

pub fn tooltip() -> HWND {
    TOOLTIP.get()
}

/// Call it when the window becomes inactive.
pub fn remember_focus(hwnd: HWND) {
    let focus = unsafe { GetFocus() };
    if unsafe { IsChild(hwnd, focus) } != 0 {
        LAST_FOCUS.set(focus);
    }
}

/// The number of mouse moves per second to record.
pub fn fps(hwnd: HWND) -> u64 {
    // Only a blank field fails. An error box would get in the way of a game.
    get_text(control(hwnd, FPS)).parse().unwrap_or_else(|_| {
        set_text(control(hwnd, FPS), &DEFAULT_FPS.to_string());
        DEFAULT_FPS
    })
}

pub fn create_controls(hwnd: HWND) {
    for Control { id, kind, text, style, .. } in CONTROLS {
        let (class, kind_style, border) = match kind {
            Kind::Button => (w!("BUTTON"), WS_TABSTOP, 0),
            Kind::Checkbox => (w!("BUTTON"), WS_TABSTOP | BS_AUTOCHECKBOX as u32, 0),
            Kind::Label => (w!("STATIC"), SS_CENTERIMAGE, 0),
            Kind::Field => (w!("EDIT"), WS_TABSTOP | ES_AUTOHSCROLL as u32, WS_EX_CLIENTEDGE),
        };
        let style = WS_CHILD | WS_VISIBLE | kind_style | style;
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
        for Control { id, tip, .. } in CONTROLS.into_iter().filter(|c| !c.tip.is_empty()) {
            let mut text = wide(tip);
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

pub fn show_state(hwnd: HWND, status: &str) {
    let (recording, playing) = (is_recording(), is_playing());
    let (record_key, stop_key) = key_labels();
    set_text(control(hwnd, RECORD), &format!("{} ({record_key})", if recording { "Stop" } else { "Record" }));
    set_text(control(hwnd, PLAY), &format!("{} ({stop_key})", if playing { "Stop" } else { "Play" }));
    set_text(control(hwnd, STATUS), status);
    document::show_title(hwnd);
    for Control { id, usable, .. } in CONTROLS {
        let enabled = match usable {
            Usable::Always => true,
            Usable::Idle => !recording && !playing,
            Usable::NotPlaying => !playing,
            Usable::NotRecording => !recording,
        };
        unsafe { EnableWindow(control(hwnd, id), enabled.into()) };
    }
}

pub fn show_line(hwnd: HWND) {
    // -1 asks for the line of the cursor.
    let line = unsafe { SendMessageW(control(hwnd, TEXT), EM_LINEFROMCHAR, usize::MAX, 0) } + 1;
    if SHOWN_LINE.replace(line) != line {
        set_text(control(hwnd, LINE), &format!("Line {line}"));
    }
}

/// Selects a line in the editor, counted from 1.
pub fn select_line(hwnd: HWND, line: usize) {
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

pub fn focus_control(hwnd: HWND) {
    let candidates = [LAST_FOCUS.get(), control(hwnd, TEXT), control(hwnd, RECORD), control(hwnd, PLAY)];
    if let Some(target) = candidates.into_iter().find(|&c| unsafe { IsWindowEnabled(c) } != 0) {
        unsafe { SetFocus(target) };
    }
}

/// Brings the window back, ready to edit.
pub fn restore(hwnd: HWND) {
    LAST_FOCUS.set(null_mut());
    unsafe {
        if IsIconic(hwnd) != 0 {
            ShowWindow(hwnd, SW_RESTORE);
        }
        SetForegroundWindow(hwnd);
    }
    focus_control(hwnd);
}

/// The "Text size" setting of Windows, from 100 to 225. Changes apply at the next start.
pub fn text_percent() -> i32 {
    static PERCENT: OnceLock<i32> = OnceLock::new();
    *PERCENT.get_or_init(|| unsafe {
        let percent =
            theme::user_setting(w!("Software\\Microsoft\\Accessibility"), w!("TextScaleFactor")).unwrap_or(100);
        // The window still has to fit the screen.
        let fits = GetSystemMetrics(SM_CXSCREEN) * 96 / GetDpiForSystem() as i32 * 100 / MIN_WIDTH;
        (percent.clamp(100, 225) as i32).min(fits).max(100)
    })
}

/// Everything in the window grows with the text, so it still fits its control.
pub fn scaled_dpi(hwnd: HWND) -> i32 {
    unsafe { GetDpiForWindow(hwnd) as i32 * text_percent() / 100 }
}

pub fn layout(hwnd: HWND) {
    unsafe {
        let dpi = scaled_dpi(hwnd);
        let mut client: RECT = std::mem::zeroed();
        GetClientRect(hwnd, &mut client);
        let (w, h) = (client.right * 96 / dpi, client.bottom * 96 / dpi);
        for Control { id, edges, .. } in CONTROLS {
            let place = |v: i32, size: i32| if v < 0 { size + v } else { v };
            let [left, top, right, bottom] = edges;
            let (left, top, right, bottom) = (place(left, w), place(top, h), place(right, w), place(bottom, h));
            let s = |v: i32| v * dpi / 96;
            MoveWindow(control(hwnd, id), s(left), s(top), s(right - left), s(bottom - top), 1);
        }
    }
}

pub fn set_fonts(hwnd: HWND) {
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
        for Control { id, .. } in CONTROLS {
            let font = if id == TEXT { mono } else { ui };
            SendMessageW(control(hwnd, id), WM_SETFONT, font as WPARAM, 1);
        }
        old.iter().for_each(|&font| _ = DeleteObject(font as HGDIOBJ));
    }
}

pub fn is_checked(hwnd: HWND, id: i32) -> bool {
    unsafe { SendMessageW(control(hwnd, id), BM_GETCHECK, 0, 0) == BST_CHECKED as LRESULT }
}

pub fn control(hwnd: HWND, id: i32) -> HWND {
    unsafe { GetDlgItem(hwnd, id) }
}

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

pub fn set_text(hwnd: HWND, text: &str) {
    unsafe { SetWindowTextW(hwnd, wide(text).as_ptr()) };
}

pub fn get_text(hwnd: HWND) -> String {
    unsafe {
        let mut buffer = vec![0u16; GetWindowTextLengthW(hwnd) as usize + 1];
        let len = GetWindowTextW(hwnd, buffer.as_mut_ptr(), buffer.len() as i32);
        String::from_utf16_lossy(&buffer[..len as usize])
    }
}
