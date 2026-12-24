//! Plays a parsed script with SendInput.

use crate::script::{Cmd, EXT, Key};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::sleep;
use std::time::{Duration, Instant};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

pub static STOP: AtomicBool = AtomicBool::new(false);

struct Player {
    /// When the next command is due. Waits add to this, so timing errors don't build up.
    due: Instant,
    held: Vec<Key>,
}

pub fn play(cmds: &[Cmd]) -> Result<(), String> {
    // Give the window underneath time to take focus after ours minimizes.
    sleep(Duration::from_millis(200));
    let mut player = Player { due: Instant::now(), held: Vec::new() };
    let result = player.run(cmds);
    // Never leave keys stuck down, even if the script was stopped halfway.
    let released = player.held.iter().rev().try_for_each(|&key| send(&[key_input(key, false)]));
    result.and(released)
}

impl Player {
    fn run(&mut self, cmds: &[Cmd]) -> Result<(), String> {
        for cmd in cmds {
            if STOP.load(Ordering::Relaxed) {
                break;
            }
            match cmd {
                Cmd::Move(x, y) => send(&[move_input(*x, *y)])?,
                Cmd::Down(key) => {
                    send(&[key_input(*key, true)])?;
                    if !self.held.contains(key) {
                        self.held.push(*key);
                    }
                }
                Cmd::Up(key) => {
                    send(&[key_input(*key, false)])?;
                    self.held.retain(|k| k != key);
                }
                Cmd::Scroll(delta) => send(&[mouse(0, 0, *delta as u32, MOUSEEVENTF_WHEEL)])?,
                Cmd::Type(text) => {
                    let inputs: Vec<INPUT> = text
                        .encode_utf16()
                        .flat_map(|c| {
                            [KEYEVENTF_UNICODE, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP].map(|f| keyboard(0, c, f))
                        })
                        .collect();
                    if !inputs.is_empty() {
                        send(&inputs)?;
                    }
                }
                Cmd::Wait(ms) => self.wait(*ms),
                Cmd::Repeat(count, body) => {
                    let mut done = 0;
                    while count.is_none_or(|n| done < n) && !STOP.load(Ordering::Relaxed) {
                        self.run(body)?;
                        done = done.saturating_add(1);
                    }
                }
            }
        }
        Ok(())
    }

    fn wait(&mut self, ms: u32) {
        self.due += Duration::from_millis(ms.into());
        while !STOP.load(Ordering::Relaxed) {
            let left = self.due.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            sleep(left.min(Duration::from_millis(50)));
        }
    }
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

fn send(inputs: &[INPUT]) -> Result<(), String> {
    let sent = unsafe { SendInput(inputs.len() as u32, inputs.as_ptr(), size_of::<INPUT>() as i32) };
    if sent as usize == inputs.len() {
        Ok(())
    } else {
        Err(format!("Windows blocked the input: {}", std::io::Error::last_os_error()))
    }
}
