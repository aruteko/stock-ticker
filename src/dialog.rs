//! The window for registering what to show: two lists, one entry per line.

use std::cell::{Cell, RefCell};

use windows::core::{w, Result, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForSystem};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::settings::{parse_list, Settings};

/// Posted to the owner after the user presses 保存.
pub const SAVED: u32 = WM_APP + 2;

const SAVE: usize = 1; // IDOK, so Enter outside the lists saves
const CANCEL: usize = 2; // IDCANCEL, so Esc closes
const JAPAN: usize = 10;
const OTHERS: usize = 11;

thread_local! {
    static WINDOW: Cell<HWND> = Cell::new(HWND::default());
    static OWNER: Cell<HWND> = Cell::new(HWND::default());
    static RESULT: RefCell<Option<(Vec<String>, Vec<String>)>> = const { RefCell::new(None) };
}

pub fn window() -> HWND {
    WINDOW.get()
}

/// The two lists the user saved, once.
pub fn take_result() -> Option<(Vec<String>, Vec<String>)> {
    RESULT.with(|r| r.borrow_mut().take())
}

fn text_of(parent: HWND, id: usize) -> String {
    unsafe {
        let Ok(edit) = GetDlgItem(Some(parent), id as i32) else {
            return String::new();
        };
        let mut buffer = vec![0u16; GetWindowTextLengthW(edit) as usize + 1];
        let len = GetWindowTextW(edit, &mut buffer) as usize;
        String::from_utf16_lossy(&buffer[..len])
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_COMMAND if wparam.0 & 0xFFFF == SAVE => {
            let lists = (parse_list(&text_of(hwnd, JAPAN)), parse_list(&text_of(hwnd, OTHERS)));
            RESULT.with(|r| *r.borrow_mut() = Some(lists));
            let _ = PostMessageW(Some(OWNER.get()), SAVED, WPARAM(0), LPARAM(0));
            let _ = DestroyWindow(hwnd);
            LRESULT(0)
        }
        WM_COMMAND if wparam.0 & 0xFFFF == CANCEL => {
            let _ = DestroyWindow(hwnd);
            LRESULT(0)
        }
        WM_DESTROY => {
            WINDOW.set(HWND::default());
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

/// Opens the window, or brings the open one to the front.
pub fn open(owner: HWND, settings: &Settings) -> Result<()> {
    unsafe {
        if !WINDOW.get().is_invalid() {
            let _ = SetForegroundWindow(WINDOW.get());
            return Ok(());
        }
        let instance = GetModuleHandleW(None)?;
        let class = w!("StockTickerDialog");
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: instance.into(),
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            hbrBackground: HBRUSH((COLOR_3DFACE.0 + 1) as isize as *mut _),
            lpszClassName: class,
            ..Default::default()
        });
        OWNER.set(owner);

        let dpi = GetDpiForSystem() as i32;
        let px = |v: i32| v * dpi / 96;
        let style = WS_CAPTION | WS_SYSMENU;
        let mut size = windows::Win32::Foundation::RECT { left: 0, top: 0, right: px(460), bottom: px(430) };
        AdjustWindowRectExForDpi(&mut size, style, false, WINDOW_EX_STYLE::default(), dpi as u32)?;
        let (w, h) = (size.right - size.left, size.bottom - size.top);
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE::default(), class, w!("銘柄の登録"), style,
            (GetSystemMetrics(SM_CXSCREEN) - w) / 2, (GetSystemMetrics(SM_CYSCREEN) - h) / 2, w, h,
            None, None, Some(instance.into()), None,
        )?;
        WINDOW.set(hwnd);

        let font = CreateFontW(
            -px(14), 0, 0, 0, FW_NORMAL.0 as i32, 0, 0, 0, DEFAULT_CHARSET, OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS, CLEARTYPE_QUALITY, 0, w!("Yu Gothic UI"),
        );
        let child = |class: PCWSTR, text: &str, style: u32, id: usize, x, y, w, h| -> Result<()> {
            let text: Vec<u16> = text.encode_utf16().chain([0]).collect();
            let border = if class == w!("EDIT") { WS_EX_CLIENTEDGE } else { WINDOW_EX_STYLE::default() };
            let control = CreateWindowExW(
                border, class, PCWSTR(text.as_ptr()), WS_CHILD | WS_VISIBLE | WINDOW_STYLE(style),
                px(x), px(y), px(w), px(h), Some(hwnd), Some(HMENU(id as *mut _)), Some(instance.into()), None,
            )?;
            SendMessageW(control, WM_SETFONT, Some(WPARAM(font.0 as usize)), Some(LPARAM(1)));
            Ok(())
        };
        let list = WS_TABSTOP.0 | WS_VSCROLL.0 | (ES_MULTILINE | ES_WANTRETURN | ES_AUTOVSCROLL) as u32;

        child(w!("STATIC"), "日本株の証券コード（1行に1つ。例: 7203）", 0, 0, 16, 12, 428, 22)?;
        child(w!("EDIT"), &settings.japan.join("\r\n"), list, JAPAN, 16, 36, 428, 150)?;
        child(w!("STATIC"), "指数・米国株・為替（「日本株＋指数・米国株・為替」で追加表示）", 0, 0, 16, 198, 428, 22)?;
        child(w!("STATIC"), "例: 日経平均、TOPIX、NYダウ、S&P500、ドル円、EURJPY、AAPL", 0x80 /* SS_NOPREFIX */, 0, 16, 220, 428, 22)?;
        child(w!("EDIT"), &settings.others.join("\r\n"), list, OTHERS, 16, 244, 428, 128)?;
        child(w!("BUTTON"), "保存", WS_TABSTOP.0 | BS_DEFPUSHBUTTON as u32, SAVE, 244, 386, 96, 30)?;
        child(w!("BUTTON"), "キャンセル", WS_TABSTOP.0, CANCEL, 348, 386, 96, 30)?;

        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
    }
    Ok(())
}
