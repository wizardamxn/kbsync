//! kbsync — mirror the screen onto a Cosmic Byte Phantom TKL's per-key RGB, from the tray.
//! Right-click the tray icon for Pause / Brightness / Start with Windows / Quit; double-click
//! toggles pause. Settings live in kbsync.ini next to the exe (fps, monitor, sat, gamma,
//! smooth, bright); `--key value` on the command line overrides them for one run.
#![windows_subsystem = "windows"]

mod capture;
mod kb;
mod sync;

use std::{
    cell::RefCell,
    ffi::c_void,
    mem::size_of,
    sync::atomic::{AtomicU32, Ordering::SeqCst},
    thread::JoinHandle,
};
use sync::{Cfg, BRIGHT, PAUSED, STATUS, STOP, ST_NO_SCREEN, ST_PAUSED, ST_SYNCING, ST_WAITING};
use windows::{
    core::{w, HSTRING, PCWSTR},
    Win32::{
        Foundation::*,
        Graphics::Gdi::{CreateBitmap, DeleteObject},
        System::{LibraryLoader::GetModuleHandleW, Registry::*, Threading::CreateMutexW},
        UI::{Shell::*, WindowsAndMessaging::*},
    },
};

const WM_TRAY: u32 = WM_APP + 1;
const ID_PAUSE: usize = 1;
const ID_AUTOSTART: usize = 2;
const ID_QUIT: usize = 3;
const ID_BRIGHT: usize = 100; // + percent
const RUN_KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const RUN_VALUE: PCWSTR = w!("kbsync");

static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);

struct App {
    cfg: Cfg,
    worker: Option<JoinHandle<()>>,
    icon_on: HICON,
    icon_off: HICON,
    shown: u8,
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

fn main() {
    unsafe {
        let _mutex = CreateMutexW(None, true, w!("Local\\kbsync-tray-single-instance"));
        if GetLastError() == ERROR_ALREADY_EXISTS {
            return; // already running in the tray
        }

        let cfg = Cfg::load();
        let worker = {
            let c = cfg.clone();
            std::thread::spawn(move || sync::run(c))
        };

        let hinst: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
        let wc = WNDCLASSW { lpfnWndProc: Some(wndproc), hInstance: hinst, lpszClassName: w!("kbsync_tray"), ..Default::default() };
        RegisterClassW(&wc);
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("kbsync_tray"),
            w!("kbsync"),
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            None,
            None,
            hinst,
            None,
        )
        .expect("create tray window");
        TASKBAR_CREATED.store(RegisterWindowMessageW(w!("TaskbarCreated")), SeqCst);

        APP.with(|a| {
            *a.borrow_mut() = Some(App { cfg, worker: Some(worker), icon_on: make_icon(false), icon_off: make_icon(true), shown: 255 })
        });
        add_icon(hwnd);
        SetTimer(hwnd, 1, 500, None);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        shutdown();
    }
}

/// Stop the engine (it restores the keyboard's own effect) and wait for it.
fn shutdown() {
    STOP.store(true, SeqCst);
    let w = APP.with(|a| a.borrow_mut().as_mut().and_then(|app| app.worker.take()));
    if let Some(w) = w {
        let _ = w.join();
    }
}

fn status_text(s: u8) -> &'static str {
    match s {
        ST_SYNCING => "syncing with your screen",
        ST_PAUSED => "paused",
        ST_NO_SCREEN => "screen capture unavailable",
        ST_WAITING => "waiting for the keyboard (USB cable)",
        _ => "",
    }
}

unsafe fn notify(hwnd: HWND, op: NOTIFY_ICON_MESSAGE) {
    let s = STATUS.load(SeqCst);
    let icon = APP.with(|a| {
        let mut a = a.borrow_mut();
        let app = a.as_mut().unwrap();
        app.shown = s;
        if s == ST_SYNCING || s == ST_NO_SCREEN { app.icon_on } else { app.icon_off }
    });
    let mut nid = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
        uCallbackMessage: WM_TRAY,
        hIcon: icon,
        ..Default::default()
    };
    let tip: Vec<u16> = format!("kbsync — {}", status_text(s)).encode_utf16().take(127).collect();
    nid.szTip[..tip.len()].copy_from_slice(&tip);
    let _ = Shell_NotifyIconW(op, &nid);
}

unsafe fn add_icon(hwnd: HWND) {
    notify(hwnd, NIM_ADD);
}

unsafe fn remove_icon(hwnd: HWND) {
    let nid = NOTIFYICONDATAW { cbSize: size_of::<NOTIFYICONDATAW>() as u32, hWnd: hwnd, uID: 1, ..Default::default() };
    let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
}

/// 32x32 keyboard glyph: rainbow keys when active, grey when paused/waiting.
unsafe fn make_icon(grey: bool) -> HICON {
    const S: usize = 32;
    let mut px = vec![0u32; S * S]; // BGRA, alpha 0 = transparent
    let (kw, gap, cols, rows) = (4usize, 1usize, 6usize, 4usize);
    let (x0, y0) = (1usize, 6usize);
    for r in 0..rows {
        for c in 0..cols {
            // bottom row: one wide space bar across the middle four keys
            if r == rows - 1 && (2..=4).contains(&c) {
                continue;
            }
            let wide = r == rows - 1 && c == 1;
            let w = if wide { kw * 4 + gap * 3 } else { kw };
            let hue = c as f32 * 50.0;
            let (rr, gg, bb) = if grey { (150, 150, 150) } else { hsv(hue) };
            for y in 0..kw {
                for x in 0..w {
                    let (px_x, px_y) = (x0 + c * (kw + gap) + x, y0 + r * (kw + gap) + y);
                    if px_x < S && px_y < S {
                        px[px_y * S + px_x] = 0xFF00_0000 | (rr << 16) | (gg << 8) | bb;
                    }
                }
            }
        }
    }
    let color = CreateBitmap(S as i32, S as i32, 1, 32, Some(px.as_ptr() as *const c_void));
    let mask_bits = vec![0u8; S * S / 8];
    let mask = CreateBitmap(S as i32, S as i32, 1, 1, Some(mask_bits.as_ptr() as *const c_void));
    let info = ICONINFO { fIcon: TRUE, xHotspot: 0, yHotspot: 0, hbmMask: mask, hbmColor: color };
    let icon = CreateIconIndirect(&info).unwrap_or_default();
    let _ = DeleteObject(color);
    let _ = DeleteObject(mask);
    icon
}

fn hsv(h: f32) -> (u32, u32, u32) {
    let x = 1.0 - ((h / 60.0) % 2.0 - 1.0).abs();
    let (r, g, b) = match (h / 60.0) as u32 {
        0 => (1.0, x, 0.0),
        1 => (x, 1.0, 0.0),
        2 => (0.0, 1.0, x),
        3 => (0.0, x, 1.0),
        4 => (x, 0.0, 1.0),
        _ => (1.0, 0.0, x),
    };
    ((r * 255.0) as u32, (g * 255.0) as u32, (b * 255.0) as u32)
}

fn autostart_enabled() -> bool {
    unsafe { RegGetValueW(HKEY_CURRENT_USER, RUN_KEY, RUN_VALUE, RRF_RT_REG_SZ, None, None, None) == ERROR_SUCCESS }
}

fn set_autostart(on: bool) {
    unsafe {
        if on {
            let exe = std::env::current_exe().unwrap_or_default();
            let cmd: Vec<u16> = format!("\"{}\"", exe.display()).encode_utf16().chain([0]).collect();
            let _ = RegSetKeyValueW(
                HKEY_CURRENT_USER,
                RUN_KEY,
                RUN_VALUE,
                REG_SZ.0,
                Some(cmd.as_ptr() as *const c_void),
                (cmd.len() * 2) as u32,
            );
        } else {
            let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN_KEY, RUN_VALUE);
        }
    }
}

fn checked(b: bool) -> MENU_ITEM_FLAGS {
    if b {
        MF_CHECKED
    } else {
        MF_UNCHECKED
    }
}

unsafe fn show_menu(hwnd: HWND) {
    let Ok(m) = CreatePopupMenu() else { return };
    let paused = PAUSED.load(SeqCst);
    let bright = BRIGHT.load(SeqCst);
    let _ = AppendMenuW(m, MF_STRING | MF_GRAYED, 0, &HSTRING::from(format!("kbsync — {}", status_text(STATUS.load(SeqCst)))));
    let _ = AppendMenuW(m, MF_SEPARATOR, 0, PCWSTR::null());
    let _ = AppendMenuW(m, MF_STRING, ID_PAUSE, if paused { w!("Resume") } else { w!("Pause") });
    if let Ok(sub) = CreatePopupMenu() {
        for p in [25u32, 50, 75, 100] {
            let _ = AppendMenuW(sub, MF_STRING | checked(bright == p), ID_BRIGHT + p as usize, &HSTRING::from(format!("{p}%")));
        }
        let _ = AppendMenuW(m, MF_POPUP, sub.0 as usize, w!("Brightness"));
    }
    let _ = AppendMenuW(m, MF_STRING | checked(autostart_enabled()), ID_AUTOSTART, w!("Start with Windows"));
    let _ = AppendMenuW(m, MF_SEPARATOR, 0, PCWSTR::null());
    let _ = AppendMenuW(m, MF_STRING, ID_QUIT, w!("Quit"));

    let mut pt = POINT::default();
    let _ = GetCursorPos(&mut pt);
    let _ = SetForegroundWindow(hwnd);
    let cmd = TrackPopupMenu(m, TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_NONOTIFY, pt.x, pt.y, 0, hwnd, None).0 as usize;
    let _ = PostMessageW(hwnd, WM_NULL, WPARAM(0), LPARAM(0));
    let _ = DestroyMenu(m);

    match cmd {
        ID_PAUSE => toggle_pause(hwnd),
        ID_AUTOSTART => set_autostart(!autostart_enabled()),
        ID_QUIT => {
            shutdown();
            let _ = DestroyWindow(hwnd);
        }
        c if c > ID_BRIGHT && c <= ID_BRIGHT + 100 => {
            let p = (c - ID_BRIGHT) as u32;
            BRIGHT.store(p, SeqCst);
            APP.with(|a| {
                if let Some(app) = a.borrow_mut().as_mut() {
                    app.cfg.bright = p;
                    app.cfg.save();
                }
            });
        }
        _ => {}
    }
}

unsafe fn toggle_pause(hwnd: HWND) {
    PAUSED.store(!PAUSED.load(SeqCst), SeqCst);
    if PAUSED.load(SeqCst) {
        STATUS.store(ST_PAUSED, SeqCst);
    }
    notify(hwnd, NIM_MODIFY);
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_TRAY => {
                match (lp.0 as u32) & 0xFFFF {
                    WM_RBUTTONUP | WM_CONTEXTMENU => show_menu(hwnd),
                    WM_LBUTTONDBLCLK => toggle_pause(hwnd),
                    _ => {}
                }
                LRESULT(0)
            }
            WM_TIMER => {
                let changed = APP.with(|a| a.borrow().as_ref().map_or(false, |app| app.shown != STATUS.load(SeqCst)));
                if changed {
                    notify(hwnd, NIM_MODIFY);
                }
                LRESULT(0)
            }
            WM_QUERYENDSESSION => LRESULT(1),
            WM_ENDSESSION => {
                if wp.0 != 0 {
                    shutdown(); // logoff/shutdown: hand the keyboard its own effect back
                }
                LRESULT(0)
            }
            WM_DESTROY => {
                remove_icon(hwnd);
                PostQuitMessage(0);
                LRESULT(0)
            }
            m if m != 0 && m == TASKBAR_CREATED.load(SeqCst) => {
                add_icon(hwnd); // Explorer restarted
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}
