#![cfg(windows)]

use std::process::{Child, Command};
use std::time::{Duration, Instant};

use engine::memory::{process_tree_breakdown, process_tree_working_set_bytes};
use tempfile::TempDir;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible, PostMessageW, WM_CLOSE,
};
use windows::core::BOOL;

struct ChildGuard(Child);
impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

struct FindWindowCtx {
    target_pid: u32,
    found: Option<HWND>,
}

unsafe extern "system" fn enum_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let ctx = unsafe { &mut *(lparam.0 as *mut FindWindowCtx) };
    let mut pid = 0u32;
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == ctx.target_pid && IsWindowVisible(hwnd).as_bool() {
            let mut buf = [0u16; 256];
            let len = GetWindowTextW(hwnd, &mut buf);
            let title = String::from_utf16_lossy(&buf[..len as usize]);
            if title == "ClearFolio" {
                ctx.found = Some(hwnd);
                return BOOL(0);
            }
        }
    }
    BOOL(1)
}

fn find_visible_window(pid: u32) -> Option<HWND> {
    let mut ctx = FindWindowCtx {
        target_pid: pid,
        found: None,
    };
    unsafe {
        let _ = EnumWindows(
            Some(enum_cb),
            LPARAM((&mut ctx as *mut FindWindowCtx) as isize),
        );
    }
    ctx.found
}

#[test]
fn tray_cold_start_and_destroy_on_close_stay_under_80mb() {
    let exe = env!("CARGO_BIN_EXE_app");

    // 1) Tray-only cold start (--minimized)
    let local_app_min = TempDir::new().expect("tempdir min");
    let start = Instant::now();
    let child_min = Command::new(exe)
        .arg("--minimized")
        .arg("--data-dir")
        .arg(local_app_min.path())
        .spawn()
        .expect("spawn app --minimized");
    let guard_min = ChildGuard(child_min);

    let db_path = local_app_min.path().join("index.db");
    let mut cold_ready_ms = None;
    while start.elapsed() < Duration::from_secs(5) {
        if db_path.exists() {
            cold_ready_ms = Some(start.elapsed().as_millis());
            break;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    let cold_ms = cold_ready_ms.expect("tray app did not initialize index.db within 5s");
    std::thread::sleep(Duration::from_millis(500));
    let tray_ws_bytes =
        process_tree_working_set_bytes(guard_min.0.id()).expect("measure tray working set");
    let tray_ws_mb = tray_ws_bytes as f64 / (1024.0 * 1024.0);
    println!("[probe] tray cold start: {cold_ms} ms, working set: {tray_ws_mb:.2} MB");
    let max_cold_ms = if cfg!(debug_assertions) { 4000 } else { 1500 };
    assert!(
        cold_ms < max_cold_ms,
        "tray cold start {cold_ms} ms exceeded {max_cold_ms} ms budget"
    );
    assert!(
        tray_ws_mb <= 80.0,
        "tray working set {tray_ws_mb:.2} MB exceeded 80 MB budget"
    );
    drop(guard_min);

    // 2) Normal launch -> wait for WebView2 window -> close window -> verify WebView2 exits <= 80 MB
    let local_app_win = TempDir::new().expect("tempdir win");
    let child_win = Command::new(exe)
        .arg("--data-dir")
        .arg(local_app_win.path())
        .spawn()
        .expect("spawn app with window");
    let pid = child_win.id();
    let mut guard_win = ChildGuard(child_win);

    let wait_win = Instant::now();
    let mut hwnd = None;
    while wait_win.elapsed() < Duration::from_secs(10) {
        if let Some(h) = find_visible_window(pid) {
            hwnd = Some(h);
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let hwnd = hwnd.expect("main window did not become visible within 10s");

    let open_wait = Instant::now();
    let mut open_ws_mb = 0.0;
    while open_wait.elapsed() < Duration::from_secs(15) {
        open_ws_mb =
            process_tree_working_set_bytes(pid).expect("open ws") as f64 / (1024.0 * 1024.0);
        // Wait until WebView2 subprocesses have initialized cleanly before posting WM_CLOSE,
        // so slow cold CI VMs do not race controller creation on exit.
        if (open_ws_mb > 85.0 && open_wait.elapsed() >= Duration::from_millis(1200))
            || open_wait.elapsed() >= Duration::from_secs(12)
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(150));
    }
    println!("[probe] window open working set: {open_ws_mb:.2} MB");

    unsafe {
        PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)).expect("WM_CLOSE");
    }

    let wait_drop = Instant::now();
    let mut idle_ws_mb = f64::MAX;
    while wait_drop.elapsed() < Duration::from_secs(20) {
        if find_visible_window(pid).is_none() {
            let ws =
                process_tree_working_set_bytes(pid).expect("idle ws") as f64 / (1024.0 * 1024.0);
            idle_ws_mb = ws;
            if ws <= 80.0 {
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(200));
    }

    println!("[probe] after window destroy working set: {idle_ws_mb:.2} MB");
    if idle_ws_mb > 80.0
        && let Ok(breakdown) = process_tree_breakdown(pid)
    {
        for (cpid, name, ws) in breakdown {
            println!(
                "[probe]   pid={cpid} exe={name} ws={:.2} MB",
                ws as f64 / (1024.0 * 1024.0)
            );
        }
    }
    assert!(
        guard_win.0.try_wait().expect("try_wait").is_none(),
        "tray host exited unexpectedly when window closed"
    );
    assert!(
        find_visible_window(pid).is_none(),
        "window should be closed"
    );
    assert!(
        idle_ws_mb <= 80.0,
        "working set after closing window was {idle_ws_mb:.2} MB (> 80 MB budget)"
    );
    drop(guard_win);
}
