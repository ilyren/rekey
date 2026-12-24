//! Sends input to Windows.

use crate::player::{Action, System};
use crate::script::{EXT, Key};
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, Ordering};
use windows_sys::Win32::Foundation::POINT;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

pub struct Windows;

/// The keys the user holds, kept up to date by the input hooks. Windows itself also counts keys that scripts press.
pub static HELD: [AtomicBool; 0x200] = [const { AtomicBool::new(false) }; 0x200];

impl System for Windows {
    fn send(&mut self, action: Action) -> Result<(), String> {
        send(action)
    }

    fn cursor(&self) -> (i32, i32) {
        let mut point = POINT::default();
        unsafe { GetCursorPos(&mut point) };
        (point.x, point.y)
    }

    fn key_for(&self, c: char) -> Option<(Key, bool)> {
        key_for(c, layout())
    }

    fn is_held(&self, key: Key) -> bool {
        HELD[usize::from(key)].load(Ordering::Relaxed)
    }
}

/// The key that types this character, and whether it needs Shift.
fn key_for(c: char, layout: HKL) -> Option<(Key, bool)> {
    let wanted = u16::try_from(u32::from(c)).ok()?;
    let found = unsafe { VkKeyScanExW(wanted, layout) };
    let (vk, modifiers) = (found as u16 & 0xFF, found >> 8);
    // Only plain and shifted keys. -1 means the layout has no such key.
    if found == -1 || modifiers & !1 != 0 {
        return None;
    }
    // Make sure it types that character: Caps Lock turns Shift around, and dead keys type nothing yet.
    let shift = modifiers == 1;
    let types = |&shift: &bool| {
        let (len, text) = translate(vk, unsafe { MapVirtualKeyW(vk.into(), MAPVK_VK_TO_VSC) }, shift, false, layout);
        len == 1 && text[0] == wanted
    };
    [shift, !shift].into_iter().find(types).map(|shift| (vk, shift))
}

/// The keyboard layout of the focused window.
pub fn layout() -> HKL {
    unsafe { GetKeyboardLayout(GetWindowThreadProcessId(GetForegroundWindow(), null_mut())) }
}

/// What a key types in this layout: the number of UTF-16 units, negative for a dead key, and the text.
pub fn translate(vk: u16, scan: u32, shift: bool, altgr: bool, layout: HKL) -> (i32, [u16; 8]) {
    const DONT_CHANGE_KEYBOARD_STATE: u32 = 4;
    let mut state = [0u8; 256];
    for (vk, down) in [(VK_SHIFT, shift), (VK_CONTROL, altgr), (VK_MENU, altgr)] {
        state[vk as usize] = if down { 0x80 } else { 0 };
    }
    let mut text = [0u16; 8];
    let len = unsafe {
        state[VK_CAPITAL as usize] = GetKeyState(VK_CAPITAL.into()) as u8 & 1;
        let (state, size) = (state.as_ptr(), text.len() as i32);
        ToUnicodeEx(vk.into(), scan, state, text.as_mut_ptr(), size, DONT_CHANGE_KEYBOARD_STATE, layout)
    };
    (len, text)
}

pub fn send(action: Action) -> Result<(), String> {
    match action {
        Action::Key(key, down) => send_inputs(&[key_input(key, down)]),
        Action::Move(x, y) => send_inputs(&[move_input(x, y)]),
        Action::MoveBy(dx, dy) => send_inputs(&[mouse(dx, dy, 0, MOUSEEVENTF_MOVE)]),
        Action::Scroll(delta) => send_inputs(&[mouse(0, 0, delta as u32, MOUSEEVENTF_WHEEL)]),
        Action::HScroll(delta) => send_inputs(&[mouse(0, 0, delta as u32, MOUSEEVENTF_HWHEEL)]),
        // All in one call: the fastest way, and other input can't get in between.
        Action::Type(text) => {
            let layout = layout();
            let mut inputs = Vec::new();
            for c in text.chars() {
                match key_for(c, layout) {
                    Some((key, true)) => inputs.extend(
                        [(VK_LSHIFT, true), (key, true), (key, false), (VK_LSHIFT, false)]
                            .map(|(k, d)| key_input(k, d)),
                    ),
                    Some((key, false)) => inputs.extend([true, false].map(|down| key_input(key, down))),
                    None => inputs.extend(plain(c)),
                }
            }
            send_inputs(&inputs)
        }
        Action::Paste(text) => send_inputs(&text.chars().flat_map(plain).collect::<Vec<_>>()),
    }
}

/// A character without a key. Most games ignore these.
fn plain(c: char) -> Vec<INPUT> {
    let units = c.encode_utf16(&mut [0; 2]).to_vec();
    let events = |c| [KEYEVENTF_UNICODE, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP].map(|f| keyboard(0, c, f));
    units.into_iter().flat_map(events).collect()
}

fn key_input(key: Key, down: bool) -> INPUT {
    let (button, data) = match (key, down) {
        (VK_LBUTTON, true) => (MOUSEEVENTF_LEFTDOWN, 0),
        (VK_LBUTTON, false) => (MOUSEEVENTF_LEFTUP, 0),
        (VK_RBUTTON, true) => (MOUSEEVENTF_RIGHTDOWN, 0),
        (VK_RBUTTON, false) => (MOUSEEVENTF_RIGHTUP, 0),
        (VK_MBUTTON, true) => (MOUSEEVENTF_MIDDLEDOWN, 0),
        (VK_MBUTTON, false) => (MOUSEEVENTF_MIDDLEUP, 0),
        (VK_XBUTTON1 | VK_XBUTTON2, _) => {
            (if down { MOUSEEVENTF_XDOWN } else { MOUSEEVENTF_XUP }, (key - VK_XBUTTON1 + 1).into())
        }
        _ => {
            let vk = key & 0xFF;
            // Games read the scan code, normal programs the virtual key, so send both.
            let scan = unsafe { MapVirtualKeyW(vk.into(), MAPVK_VK_TO_VSC) } as u16;
            let mut flags = if down { 0 } else { KEYEVENTF_KEYUP };
            if key & EXT != 0 {
                flags |= KEYEVENTF_EXTENDEDKEY;
            }
            return keyboard(vk, scan, flags);
        }
    };
    mouse(0, 0, data, button)
}

fn move_input(x: i32, y: i32) -> INPUT {
    // SendInput wants 0..65535 across all monitors. Rounding up lands on the exact pixel.
    let scale = |value: i32, origin, size| {
        let (origin, size) = unsafe { (GetSystemMetrics(origin), GetSystemMetrics(size).max(1)) };
        let size = i64::from(size);
        let offset = (i64::from(value) - i64::from(origin)).clamp(0, size - 1);
        ((offset * 65536 + size - 1) / size) as i32
    };
    mouse(
        scale(x, SM_XVIRTUALSCREEN, SM_CXVIRTUALSCREEN),
        scale(y, SM_YVIRTUALSCREEN, SM_CYVIRTUALSCREEN),
        0,
        MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
    )
}

fn mouse(dx: i32, dy: i32, data: u32, flags: MOUSE_EVENT_FLAGS) -> INPUT {
    let mi = MOUSEINPUT { dx, dy, mouseData: data, dwFlags: flags, time: 0, dwExtraInfo: 0 };
    INPUT { r#type: INPUT_MOUSE, Anonymous: INPUT_0 { mi } }
}

fn keyboard(vk: u16, scan: u16, flags: KEYBD_EVENT_FLAGS) -> INPUT {
    let ki = KEYBDINPUT { wVk: vk, wScan: scan, dwFlags: flags, time: 0, dwExtraInfo: 0 };
    INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki } }
}

fn send_inputs(inputs: &[INPUT]) -> Result<(), String> {
    let sent = unsafe { SendInput(inputs.len() as u32, inputs.as_ptr(), size_of::<INPUT>() as i32) };
    if sent as usize == inputs.len() {
        Ok(())
    } else {
        Err(format!("Windows blocked the input: {}", std::io::Error::last_os_error()))
    }
}
