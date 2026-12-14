//! Notification-area icon and its menu.

use windows::core::{w, Result, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::settings::{Mode, Settings, Speed};

pub const CALLBACK: u32 = WM_APP + 1;

#[derive(Clone, Copy)]
pub enum Choice {
    Mode(Mode),
    Register,
    Speed(Speed),
    Fade,
    Transparent,
    Quit,
}

fn data(host: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: host,
        uID: 1,
        ..Default::default()
    }
}

pub fn add(host: HWND) -> Result<()> {
    let mut icon = data(host);
    icon.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
    icon.uCallbackMessage = CALLBACK;
    icon.hIcon = unsafe { LoadIconW(None, IDI_APPLICATION)? };
    for (slot, unit) in icon.szTip.iter_mut().zip("株価の帯".encode_utf16()) {
        *slot = unit;
    }
    unsafe { Shell_NotifyIconW(NIM_ADD, &icon).ok() }
}

pub fn remove(host: HWND) {
    let _ = unsafe { Shell_NotifyIconW(NIM_DELETE, &data(host)) };
}

/// Appends one line and remembers what picking it means; ids start at 1.
fn item(menu: HMENU, choices: &mut Vec<Choice>, label: PCWSTR, checked: bool, choice: Choice) {
    choices.push(choice);
    let flags = if checked { MF_STRING | MF_CHECKED } else { MF_STRING };
    let _ = unsafe { AppendMenuW(menu, flags, choices.len(), label) };
}

fn line(menu: HMENU) {
    let _ = unsafe { AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null()) };
}

/// Shows the menu at the mouse pointer and returns what was picked.
pub fn menu(host: HWND, s: &Settings) -> Option<Choice> {
    unsafe {
        let menu = CreatePopupMenu().ok()?;
        let speeds = CreatePopupMenu().ok()?;
        let mut choices = Vec::new();
        let c = &mut choices;

        for (label, mode) in [
            (w!("日本株（登録した銘柄）"), Mode::Japan),
            (w!("日本株＋指数・米国株・為替"), Mode::Mixed),
            (w!("値上がり・値下がり上位"), Mode::Movers),
            (w!("ニュース（NHK主要ニュース）"), Mode::News),
        ] {
            item(menu, c, label, s.mode == mode, Choice::Mode(mode));
        }
        line(menu);
        item(menu, c, w!("銘柄の登録..."), false, Choice::Register);
        line(menu);
        for (label, speed) in [(w!("遅い"), Speed::Slow), (w!("普通"), Speed::Normal), (w!("速い"), Speed::Fast)] {
            item(speeds, c, label, s.speed == speed, Choice::Speed(speed));
        }
        let _ = AppendMenuW(menu, MF_POPUP, speeds.0 as usize, w!("流れる速さ"));
        item(menu, c, w!("左右の端をグラデーションにする"), s.fade, Choice::Fade);
        item(menu, c, w!("背景を透過する"), s.transparent, Choice::Transparent);
        line(menu);
        item(menu, c, w!("終了"), false, Choice::Quit);

        let mut at = POINT::default();
        let _ = GetCursorPos(&mut at);
        // Without this the menu stays open after clicking elsewhere.
        let _ = SetForegroundWindow(host);
        let picked = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON, at.x, at.y, None, host, None);
        let _ = PostMessageW(Some(host), WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(menu); // also destroys the submenu

        choices.get((picked.0 as usize).checked_sub(1)?).copied()
    }
}
