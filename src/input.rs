//! Sends input to Windows.

use crate::player::Action;
use crate::script::{EXT, Key};
use windows_sys::Win32::Foundation::POINT;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

pub fn send(action: Action) -> Result<(), String> {
    match action {
        Action::Key(key, down) => send_inputs(&[key_input(key, down)]),
        Action::Move(x, y) => send_inputs(&[move_input(x, y)]),
        Action::MoveBy(dx, dy) => send_inputs(&[mouse(dx, dy, 0, MOUSEEVENTF_MOVE)]),
        Action::Scroll(delta) => send_inputs(&[mouse(0, 0, delta as u32, MOUSEEVENTF_WHEEL)]),
        Action::HScroll(delta) => send_inputs(&[mouse(0, 0, delta as u32, MOUSEEVENTF_HWHEEL)]),
        Action::Type(text) => {
            let inputs: Vec<INPUT> = text
                .encode_utf16()
                .flat_map(|c| [KEYEVENTF_UNICODE, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP].map(|f| keyboard(0, c, f)))
                .collect();
            if inputs.is_empty() { Ok(()) } else { send_inputs(&inputs) }
        }
    }
}

pub fn cursor() -> (i32, i32) {
    let mut point = POINT::default();
    unsafe { GetCursorPos(&mut point) };
    (point.x, point.y)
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
