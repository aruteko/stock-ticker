//! Starts the app at sign-in through the current user's Run key.

use windows::core::w;
use windows::Win32::System::Registry::{RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ};

/// Points the Run entry at the program that is running now.
pub fn register() {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let command: Vec<u16> = format!("\"{}\"", exe.display()).encode_utf16().chain([0]).collect();
    let result = unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run"),
            w!("StockTicker"),
            REG_SZ.0,
            Some(command.as_ptr() as *const _),
            (command.len() * 2) as u32,
        )
    };
    if result.is_err() {
        eprintln!("autostart: {result:?}");
    }
}
