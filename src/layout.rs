//! Finds the free stretch of the primary taskbar: left of the Start button when
//! the icons are centred, right of the icons when they are left-aligned.

use windows::core::{w, BOOL, PCWSTR, Result};
use windows::Win32::Foundation::{HWND, LPARAM, RECT};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
use windows::Win32::UI::Accessibility::{CUIAutomation, IUIAutomation, TreeScope_Descendants};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumChildWindows, FindWindowW, GetClassNameW, GetParent, GetWindowRect, IsWindowVisible,
};

const MIN_WIDTH: i32 = 160;
const MARGIN: i32 = 8;

pub fn taskbar() -> Result<HWND> {
    unsafe { FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null()) }
}

pub fn automation() -> Result<IUIAutomation> {
    unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER) }
}

/// Windows centres the taskbar icons unless this value says 0.
fn centred() -> bool {
    let mut value = 1u32;
    let mut size = size_of::<u32>() as u32;
    let _ = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced"),
            w!("TaskbarAl"),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut value as *mut u32 as *mut _),
            Some(&mut size),
        )
    };
    value != 0
}

struct Children {
    taskbar: HWND,
    width: i32,
    spans: Vec<(i32, i32)>,
}

/// Other programs' windows placed directly inside the taskbar.
unsafe extern "system" fn collect_child(hwnd: HWND, data: LPARAM) -> BOOL {
    let state = &mut *(data.0 as *mut Children);
    let direct = GetParent(hwnd).map(|p| p == state.taskbar).unwrap_or(false);
    if direct && IsWindowVisible(hwnd).as_bool() {
        let mut class = [0u16; 128];
        let len = GetClassNameW(hwnd, &mut class) as usize;
        let class = String::from_utf16_lossy(&class[..len]);
        let mut r = RECT::default();
        // ReBarWindow32 is a leftover whose width does not match what is drawn.
        if class != "ReBarWindow32" && GetWindowRect(hwnd, &mut r).is_ok() {
            let width = r.right - r.left;
            if width > 0 && width < state.width {
                state.spans.push((r.left, r.right));
            }
        }
    }
    true.into()
}

/// Screen rectangle for the band, or None when there is no wide enough room.
pub fn free_rect(uia: &IUIAutomation) -> Result<Option<RECT>> {
    unsafe {
        let bar = taskbar()?;
        let mut bar_rect = RECT::default();
        GetWindowRect(bar, &mut bar_rect)?;

        let mut children = Children {
            taskbar: bar,
            width: bar_rect.right - bar_rect.left,
            spans: Vec::new(),
        };
        let _ = EnumChildWindows(Some(bar), Some(collect_child), LPARAM(&mut children as *mut _ as isize));
        let mut spans = children.spans;

        let found = uia
            .ElementFromHandle(bar)?
            .FindAll(TreeScope_Descendants, &uia.CreateTrueCondition()?)?;
        let mut start = None;
        for i in 0..found.Length()? {
            let element = found.GetElement(i)?;
            let id = element.CurrentAutomationId().map(|s| s.to_string()).unwrap_or_default();
            let class = element.CurrentClassName().map(|s| s.to_string()).unwrap_or_default();
            let occupies = matches!(
                id.as_str(),
                "StartButton" | "SearchButton" | "TaskViewButton" | "WidgetsButton"
            ) || class.starts_with("Taskbar.TaskListButton")
                || class.starts_with("SystemTray.");
            if occupies {
                let r = element.CurrentBoundingRectangle()?;
                if r.right > r.left {
                    spans.push((r.left, r.right));
                    if id == "StartButton" {
                        start = Some((r.left, r.right));
                    }
                }
            }
        }
        // Without the Start button the tree is incomplete, so no gap can be trusted.
        let Some((start_left, start_right)) = start else {
            return Ok(None);
        };
        let centred = centred();

        spans.sort_unstable();
        spans.push((bar_rect.right, bar_rect.right));
        let mut cursor = bar_rect.left;
        for (left, right) in spans {
            let right_side = if centred { left <= start_left } else { cursor >= start_right };
            if right_side && left - cursor >= MIN_WIDTH + 2 * MARGIN {
                return Ok(Some(RECT {
                    left: cursor + MARGIN,
                    top: bar_rect.top,
                    right: left - MARGIN,
                    bottom: bar_rect.bottom,
                }));
            }
            cursor = cursor.max(right);
        }
        Ok(None)
    }
}
