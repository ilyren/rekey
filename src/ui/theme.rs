//! Light and dark mode.

use super::controls::{self, CONTROLS, Control, FPS, Kind, control, get_text, wide};
use std::cell::Cell;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Dwm::{DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute};
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows_sys::Win32::UI::Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW};
use windows_sys::Win32::UI::Controls::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;
use windows_sys::core::{BOOL, PCWSTR};
use windows_sys::w;

// Dark mode, as 0xBBGGRR.
const DARK_WINDOW: COLORREF = 0x202020;
const DARK_FIELD: COLORREF = 0x2B2B2B;
const DARK_TEXT: COLORREF = 0xF0F0F0;
const DARK_DISABLED_TEXT: COLORREF = 0x909090;

thread_local! {
    static DARK: Cell<bool> = const { Cell::new(false) };
}

/// Answers the messages that ask for colors. `None` leaves them to Windows.
pub fn paint(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
    if !DARK.get() {
        return None;
    }
    let is_kind = |kind| CONTROLS.iter().any(|c| c.kind == kind && control(hwnd, c.id) == lparam as HWND);
    unsafe {
        match msg {
            WM_ERASEBKGND => {
                let mut client: RECT = std::mem::zeroed();
                GetClientRect(hwnd, &mut client);
                fill(wparam as HDC, &client, DARK_WINDOW);
                Some(1)
            }
            // Edit controls send WM_CTLCOLORSTATIC while they are disabled.
            WM_CTLCOLOREDIT | WM_CTLCOLORSTATIC | WM_CTLCOLORBTN => {
                let hdc = wparam as HDC;
                let color = if is_kind(Kind::Field) { DARK_FIELD } else { DARK_WINDOW };
                SetTextColor(hdc, DARK_TEXT);
                SetBkColor(hdc, color);
                SetDCBrushColor(hdc, color);
                Some(GetStockObject(DC_BRUSH) as LRESULT)
            }
            WM_NOTIFY => {
                let header = &*(lparam as *const NMHDR);
                let is_checkbox = CONTROLS.iter().any(|c| c.kind == Kind::Checkbox && c.id as usize == header.idFrom);
                (header.code == NM_CUSTOMDRAW && is_checkbox)
                    .then(|| draw_dark_checkbox(&*(lparam as *const NMCUSTOMDRAW)) as LRESULT)
            }
            _ => None,
        }
    }
}

/// Reads a number from the settings of the user. Missing until the setting is changed for the first time.
pub fn user_setting(key: PCWSTR, name: PCWSTR) -> Option<u32> {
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
pub fn update_theme(hwnd: HWND) {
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
        for Control { id, .. } in CONTROLS {
            let name = if id == FPS { w!("DarkMode_CFD") } else { w!("DarkMode_Explorer") };
            SetWindowTheme(control(hwnd, id), style(name), null());
        }
        SetWindowTheme(controls::tooltip(), style(w!("DarkMode_Explorer")), null());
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
