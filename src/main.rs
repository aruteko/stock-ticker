//! An LED quote band drawn over the free part of the Windows taskbar.
//! Everything is operated from the notification-area icon; clicking an entry on
//! the band opens its page.
//!
//! For testing: `--config FILE`, `--seconds N` (quit after N seconds; also skips
//! autostart and the single-instance check) and `--no-open` (log links only).
#![windows_subsystem = "windows"]

mod autostart;
mod dialog;
mod layout;
mod led;
mod news;
mod quotes;
mod settings;
mod surface;
mod tray;

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use windows::core::{w, Result, PCWSTR};
use windows::Win32::Foundation::{
    GetLastError, ERROR_ALREADY_EXISTS, HWND, LPARAM, LRESULT, RECT, WPARAM,
};
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::*;

use settings::Settings;

/// Time between quote updates, and the shorter wait after a failed one.
const REFRESH: Duration = Duration::from_secs(5 * 60);
const RETRY: Duration = Duration::from_secs(60);

struct Shared {
    settings: Settings,
    rect: Option<RECT>,
    entries: Vec<quotes::Entry>,
    version: u64,
}

struct App {
    shared: Arc<Mutex<Shared>>,
    /// Wakes the quote thread when what is shown changes.
    refetch: Sender<()>,
    config: PathBuf,
    strip: Option<led::Strip>,
    version: u64,
    /// LED column at the left edge of the next frame, and of the one on screen.
    offset: usize,
    drawn: usize,
    /// Fraction of a column not yet scrolled.
    phase: f32,
    surface: Option<surface::Surface>,
    placed: Option<RECT>,
    visible: bool,
    started: Instant,
    limit: Option<Duration>,
    open_links: bool,
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
    static BAND: Cell<HWND> = Cell::new(HWND::default());
    static TASKBAR_CREATED: Cell<u32> = const { Cell::new(0) };
}

/// Runs `f` unless the state is already in use further up the stack.
fn with_app<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|cell| cell.try_borrow_mut().ok().and_then(|mut slot| slot.as_mut().map(f)))
}

/// True when the foreground window covers the whole primary monitor.
fn fullscreen_active() -> bool {
    unsafe {
        let front = GetForegroundWindow();
        if front.is_invalid() {
            return false;
        }
        let mut class = [0u16; 64];
        let len = GetClassNameW(front, &mut class) as usize;
        let class = String::from_utf16_lossy(&class[..len]);
        if matches!(class.as_str(), "Progman" | "WorkerW" | "Shell_TrayWnd") {
            return false;
        }
        let monitor = MonitorFromWindow(front, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let mut r = RECT::default();
        if !GetMonitorInfoW(monitor, &mut info).as_bool() || GetWindowRect(front, &mut r).is_err() {
            return false;
        }
        let m = info.rcMonitor;
        info.dwFlags & 1 != 0 // primary monitor only
            && r.left <= m.left && r.top <= m.top && r.right >= m.right && r.bottom >= m.bottom
    }
}

/// Creates the band as a window owned by the taskbar, so Windows keeps it above.
fn create_band() -> Result<HWND> {
    unsafe {
        let instance = GetModuleHandleW(None)?;
        CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
            w!("StockTickerBand"),
            w!("stock ticker"),
            WS_POPUP,
            0, 0, 0, 0,
            Some(layout::taskbar()?),
            None,
            Some(instance.into()),
            None,
        )
    }
}

/// Draws the next frame, creating the band again if the taskbar took it away.
fn tick(app: &mut App) {
    let mut hwnd = BAND.get();
    if hwnd.is_invalid() || !unsafe { IsWindow(Some(hwnd)) }.as_bool() {
        let Ok(created) = create_band() else {
            return;
        };
        hwnd = created;
        BAND.set(hwnd);
        app.visible = false;
    }

    let (rect, style, speed) = {
        let shared = app.shared.lock().unwrap();
        if shared.version != app.version {
            app.version = shared.version;
            app.strip = led::Strip::new(&shared.entries).ok();
            // Keep the place, so a long list is not restarted by every update.
            if let Some(strip) = &app.strip {
                app.offset %= strip.width;
            }
        }
        let s = &shared.settings;
        let style = led::Style { fade: s.fade, transparent: s.transparent };
        (shared.rect, style, s.speed)
    };

    let target = rect.filter(|_| app.strip.is_some() && !fullscreen_active());
    let Some(mut r) = target else {
        // Ask the window itself, not only our own note: something else (the taskbar, for
        // one) can show it again while a full-screen window is up, and it must go away again.
        if app.visible || unsafe { IsWindowVisible(hwnd) }.as_bool() {
            if app.visible {
                eprintln!("hidden");
            }
            unsafe {
                let _ = ShowWindow(hwnd, SW_HIDE);
            }
            app.visible = false;
        }
        return;
    };
    // Centre the band in the taskbar.
    let height = led::HEIGHT.min((r.bottom - r.top) as usize);
    r.top += (r.bottom - r.top - height as i32) / 2;
    r.bottom = r.top + height as i32;
    let width = (r.right - r.left) as usize;
    if app.surface.as_ref().is_none_or(|s| s.width != width || s.height != height) {
        app.surface = surface::Surface::new(width, height).ok();
    }
    let (Some(strip), Some(surface)) = (&app.strip, &mut app.surface) else {
        return;
    };
    strip.compose(surface.pixels(), width, height, app.offset % strip.width, style);
    if let Err(e) = surface.present(hwnd, r) {
        eprintln!("present: {e}");
    }
    app.drawn = app.offset;
    app.phase += speed.dots_per_frame();
    app.offset = (app.offset + app.phase as usize) % strip.width;
    app.phase = app.phase.fract();

    // Shown only after the first frame is in place, to avoid a blank flash.
    if !app.visible || app.placed != Some(r) {
        eprintln!("shown at x={} y={} w={width} h={height}", r.left, r.top);
        unsafe {
            let _ = SetWindowPos(
                hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
        }
        app.visible = true;
        app.placed = Some(r);
    }
}

/// Opens the page of the entry under the pointer, `x` pixels into the band.
fn click(x: i32) {
    let link = with_app(|app| {
        let column = app.drawn + x.max(0) as usize / led::PITCH;
        let url = app.strip.as_ref()?.link_at(column)?.to_string();
        Some((url, app.open_links))
    });
    let Some(Some((url, open))) = link else {
        return;
    };
    eprintln!("open {url}");
    if open {
        let wide: Vec<u16> = url.encode_utf16().chain([0]).collect();
        unsafe {
            ShellExecuteW(None, w!("open"), PCWSTR(wide.as_ptr()), None, None, SW_SHOWNORMAL);
        }
    }
}

/// Changes the settings, saves them, and fetches again if the list changed.
fn change(edit: impl FnOnce(&mut Settings)) {
    with_app(|app| {
        let mut shared = app.shared.lock().unwrap();
        let before = shared.settings.clone();
        edit(&mut shared.settings);
        let after = &shared.settings;
        if let Err(e) = after.save(&app.config) {
            eprintln!("save: {e}");
        }
        if (before.mode, &before.japan, &before.others) != (after.mode, &after.japan, &after.others) {
            let _ = app.refetch.send(());
        }
    });
}

fn show_menu(host: HWND) {
    // No borrow is held while the menu is open: the band keeps moving under it.
    let Some(current) = with_app(|app| app.shared.lock().unwrap().settings.clone()) else {
        return;
    };
    match tray::menu(host, &current) {
        Some(tray::Choice::Mode(mode)) => change(|s| s.mode = mode),
        Some(tray::Choice::Speed(speed)) => change(|s| s.speed = speed),
        Some(tray::Choice::Fade) => change(|s| s.fade = !s.fade),
        Some(tray::Choice::Transparent) => change(|s| s.transparent = !s.transparent),
        Some(tray::Choice::Register) => {
            if let Err(e) = dialog::open(host, &current) {
                eprintln!("dialog: {e}");
            }
        }
        Some(tray::Choice::Quit) => unsafe {
            let _ = DestroyWindow(host);
        },
        None => {}
    }
}

/// The hidden window that lives as long as the app: icon, timer and messages.
unsafe extern "system" fn hostproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_TIMER => {
            let done = with_app(|app| {
                let done = app.limit.is_some_and(|limit| app.started.elapsed() >= limit);
                if !done {
                    tick(app);
                }
                done
            });
            if done == Some(true) {
                let _ = DestroyWindow(hwnd);
            }
            LRESULT(0)
        }
        tray::CALLBACK => {
            if matches!(lparam.0 as u32, WM_LBUTTONUP | WM_RBUTTONUP) {
                show_menu(hwnd);
            }
            LRESULT(0)
        }
        dialog::SAVED => {
            if let Some((japan, others)) = dialog::take_result() {
                change(|s| {
                    s.japan = japan;
                    s.others = others;
                });
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            let band = BAND.replace(HWND::default());
            if !band.is_invalid() {
                let _ = DestroyWindow(band);
            }
            tray::remove(hwnd);
            eprintln!("closed");
            PostQuitMessage(0);
            LRESULT(0)
        }
        // Explorer restarted: the icon is gone and the band lost its owner.
        _ if msg != 0 && msg == TASKBAR_CREATED.get() => {
            eprintln!("taskbar recreated");
            let band = BAND.replace(HWND::default());
            if !band.is_invalid() {
                let _ = DestroyWindow(band);
            }
            if let Err(e) = tray::add(hwnd) {
                eprintln!("tray: {e}");
            }
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

unsafe extern "system" fn bandproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_LBUTTONUP => {
            click((lparam.0 & 0xFFFF) as i16 as i32);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

/// Looks up the free space every two seconds, and quotes now and then.
fn background(shared: Arc<Mutex<Shared>>, refetch: Receiver<()>) {
    thread::spawn({
        let shared = shared.clone();
        move || {
            let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            let uia = match layout::automation() {
                Ok(uia) => uia,
                Err(e) => return eprintln!("UI Automation unavailable: {e}"),
            };
            loop {
                let rect = layout::free_rect(&uia).unwrap_or_else(|e| {
                    eprintln!("layout: {e}");
                    None
                });
                shared.lock().unwrap().rect = rect;
                thread::sleep(Duration::from_secs(2));
            }
        }
    });
    thread::spawn(move || loop {
        let settings = shared.lock().unwrap().settings.clone();
        let (entries, wait) = match quotes::fetch(&settings) {
            Ok(entries) => {
                eprintln!("fetched {} entries ({:?})", entries.len(), settings.mode);
                (entries, REFRESH)
            }
            Err(e) => {
                eprintln!("fetch: {e}");
                (vec![quotes::Entry::notice("取得できません")], RETRY)
            }
        };
        {
            let mut shared = shared.lock().unwrap();
            shared.entries = entries;
            shared.version += 1;
        }
        let _ = refetch.recv_timeout(wait);
        while refetch.try_recv().is_ok() {}
    });
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let value = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1));
    let limit = value("--seconds").and_then(|s| s.parse().ok()).map(Duration::from_secs);
    let config = value("--config").map(PathBuf::from).unwrap_or_else(settings::default_path);
    let open_links = !args.iter().any(|a| a == "--no-open");

    unsafe {
        if limit.is_none() {
            // Autostart plus a manual start must not draw two bands.
            let _mutex = CreateMutexW(None, false, w!("Local\\StockTickerSingleInstance"))?;
            if GetLastError() == ERROR_ALREADY_EXISTS {
                return Ok(());
            }
            autostart::register();
        }

        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let instance = GetModuleHandleW(None)?;
        for (class, procedure) in [
            (w!("StockTickerBand"), bandproc as unsafe extern "system" fn(_, _, _, _) -> _),
            (w!("StockTickerHost"), hostproc),
        ] {
            RegisterClassW(&WNDCLASSW {
                lpfnWndProc: Some(procedure),
                hInstance: instance.into(),
                hCursor: LoadCursorW(None, IDC_ARROW)?,
                lpszClassName: class,
                ..Default::default()
            });
        }

        let settings = Settings::load(&config);
        let shared = Arc::new(Mutex::new(Shared { settings, rect: None, entries: Vec::new(), version: 0 }));
        let (sender, receiver) = mpsc::channel();
        APP.with(|cell| {
            *cell.borrow_mut() = Some(App {
                shared: shared.clone(),
                refetch: sender,
                config,
                strip: None,
                version: 0,
                offset: 0,
                drawn: 0,
                phase: 0.0,
                surface: None,
                placed: None,
                visible: false,
                started: Instant::now(),
                limit,
                open_links,
            });
        });

        TASKBAR_CREATED.set(RegisterWindowMessageW(w!("TaskbarCreated")));
        let host = CreateWindowExW(
            WS_EX_TOOLWINDOW, w!("StockTickerHost"), w!("stock ticker"), WS_POPUP,
            0, 0, 0, 0, None, None, Some(instance.into()), None,
        )?;
        // At sign-in the notification area may not exist yet; it then announces
        // itself with TaskbarCreated and the icon is added there.
        if let Err(e) = tray::add(host) {
            eprintln!("tray: {e}");
        }
        background(shared, receiver);
        SetTimer(Some(host), 1, 30, None);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let dialog = dialog::window();
            if !dialog.is_invalid() && IsDialogMessageW(dialog, &msg).as_bool() {
                continue;
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    Ok(())
}
