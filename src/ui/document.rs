//! The script in the window: its file, and whether it is saved.

use super::controls::*;
use super::session::{is_playing, is_recording, toggle_record};
use super::{ask, error, idle_status};
use crate::files;
use std::cell::{Cell, RefCell};
use std::ffi::OsString;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::PathBuf;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::UI::Controls::Dialogs::*;
use windows_sys::Win32::UI::Controls::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;
use windows_sys::w;

thread_local! {
    static PATH: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
    /// The text is a recording that nobody has edited, so the next one can replace it without asking.
    static UNTOUCHED_RECORDING: Cell<bool> = const { Cell::new(false) };
}

pub fn load(hwnd: HWND, path: PathBuf) {
    match files::read_script(&path) {
        Ok(text) => {
            set_text(control(hwnd, TEXT), &text);
            set_path(hwnd, Some(path));
            show_state(hwnd, &idle_status());
        }
        Err(e) => error(hwnd, &e),
    }
}

/// Puts a recording in place of the script.
pub fn show_recording(hwnd: HWND, text: &str) {
    // Ctrl+Z only goes back one step, so it can't be the only way to get unsaved changes back.
    let question = w!("The recording replaces the script in the window. Save your changes to it first?");
    while is_unsaved(hwnd) && !UNTOUCHED_RECORDING.get() && ask(hwnd, question, MB_YESNO) == IDYES && !save(hwnd, false)
    {
    }
    let text = wide(&files::with_crlf(text));
    unsafe {
        // Replacing the selection, unlike setting the text, lets Ctrl+Z bring the old script back.
        SendMessageW(control(hwnd, TEXT), EM_SETSEL, 0, -1);
        SendMessageW(control(hwnd, TEXT), EM_REPLACESEL, 1, text.as_ptr() as LPARAM);
        SendMessageW(control(hwnd, TEXT), EM_SETMODIFY, 1, 0);
    }
    UNTOUCHED_RECORDING.set(true);
    // A new recording must not silently save over the previous file.
    set_path(hwnd, None);
}

/// Returns whether the script is saved now.
pub fn save(hwnd: HWND, ask_where: bool) -> bool {
    let known = if ask_where { None } else { PATH.with_borrow(|p| p.clone()) };
    let Some(path) = known.or_else(|| pick_file(hwnd, true)) else {
        return false;
    };
    match files::write_script(&path, &get_text(control(hwnd, TEXT))) {
        Ok(()) => {
            unsafe { SendMessageW(control(hwnd, TEXT), EM_SETMODIFY, 0, 0) };
            set_text(control(hwnd, STATUS), &format!("Saved {}", path.file_name().unwrap_or_default().display()));
            set_path(hwnd, Some(path));
            true
        }
        Err(e) => {
            error(hwnd, &e);
            false
        }
    }
}

pub fn pick_file(hwnd: HWND, saving: bool) -> Option<PathBuf> {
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

pub fn is_unsaved(hwnd: HWND) -> bool {
    let text = control(hwnd, TEXT);
    // Without a file, an empty script is nothing to save.
    let worth_saving = || unsafe { GetWindowTextLengthW(text) } > 0 || PATH.with_borrow(|p| p.is_some());
    unsafe { SendMessageW(text, EM_GETMODIFY, 0, 0) != 0 && worth_saving() }
}

pub fn can_discard(hwnd: HWND) -> bool {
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

pub fn can_close(hwnd: HWND) -> bool {
    if is_recording() {
        // Puts the recording in the window, so it counts as unsaved.
        toggle_record(hwnd);
    }
    can_discard(hwnd)
}

fn set_path(hwnd: HWND, path: Option<PathBuf>) {
    PATH.set(path);
    show_title(hwnd);
}

/// The taskbar shows the title while the window is minimized, so the state comes first.
pub fn show_title(hwnd: HWND) {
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

pub fn text_changed(hwnd: HWND) {
    UNTOUCHED_RECORDING.set(false);
    show_title(hwnd);
    // "Saved" and the like are no longer true.
    let (status, idle) = (control(hwnd, STATUS), idle_status());
    if !is_recording() && !is_playing() && get_text(status) != idle {
        set_text(status, &idle);
    }
}
