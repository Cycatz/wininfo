//! Windows: the foreground window from user32. No permission needed.
//!
//! `app_id` is the program's file name without ".exe", such as "firefox".
//! Store (UWP) apps report their frame host, "ApplicationFrameHost".

use std::time::Duration;

use windows_sys::Win32::Foundation::{CloseHandle, HWND, LPARAM, RECT};
use windows_sys::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GW_OWNER, GWL_EXSTYLE, GetForegroundWindow, GetWindow, GetWindowLongW, GetWindowRect,
    GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindowVisible, IsZoomed, WS_EX_TOOLWINDOW,
};

use crate::{Backend, Backends, Geometry, Window};

pub(crate) struct Platform {
    enabled: bool,
    seen: bool,
}

impl Platform {
    pub fn new(backends: Backends, _explicit: bool, _connect: bool) -> Platform {
        Platform { enabled: backends.contains(Backend::Windows), seen: false }
    }

    pub fn dispatch(&mut self) {}

    pub fn active(&mut self) -> Option<Window> {
        if !self.enabled {
            return None;
        }
        // SAFETY: no arguments; may return null.
        let hwnd = unsafe { GetForegroundWindow() };
        if hwnd.is_null() {
            return None;
        }
        self.seen = true;
        Some(describe(hwnd, true))
    }

    pub fn list(&mut self) -> Option<Vec<Window>> {
        if !self.enabled {
            return None;
        }
        let mut handles: Vec<HWND> = Vec::new();
        // SAFETY: the callback only runs during EnumWindows, while
        // `handles` is alive.
        unsafe { EnumWindows(Some(collect), &mut handles as *mut Vec<HWND> as LPARAM) };
        // SAFETY: no arguments.
        let front = unsafe { GetForegroundWindow() };
        self.seen = true;
        Some(handles.into_iter().map(|h| describe(h, h == front)).collect())
    }

    pub fn wait(&mut self, interval: Duration) -> bool {
        std::thread::sleep(interval);
        false
    }

    pub fn seen(&self) -> Vec<Backend> {
        if self.seen { vec![Backend::Windows] } else { Vec::new() }
    }
}

/// Keeps the windows a taskbar would show: visible, not owned by another
/// window, not a tool window, with a title.
unsafe extern "system" fn collect(hwnd: HWND, data: LPARAM) -> windows_sys::core::BOOL {
    // SAFETY: data is the Vec passed to EnumWindows above.
    let handles = unsafe { &mut *(data as *mut Vec<HWND>) };
    // SAFETY: hwnd comes from EnumWindows.
    let shown = unsafe {
        IsWindowVisible(hwnd) != 0
            && GetWindow(hwnd, GW_OWNER).is_null()
            && GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW == 0
    };
    if shown && !title(hwnd).is_empty() {
        handles.push(hwnd);
    }
    1
}

fn title(hwnd: HWND) -> String {
    let mut buf = [0u16; 512];
    // SAFETY: buf holds 512 units; the call writes at most that many.
    let len = unsafe { GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
    String::from_utf16_lossy(&buf[..len.max(0) as usize])
}

/// The program's file name without ".exe".
fn program(pid: u32) -> Option<String> {
    // SAFETY: a plain handle request; closed below.
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if handle.is_null() {
        return None;
    }
    let mut buf = [0u16; 1024];
    let mut len = buf.len() as u32;
    // SAFETY: buf holds len units.
    let ok = unsafe { QueryFullProcessImageNameW(handle, PROCESS_NAME_WIN32, buf.as_mut_ptr(), &mut len) };
    // SAFETY: the handle is ours.
    unsafe { CloseHandle(handle) };
    if ok == 0 {
        return None;
    }
    let path = String::from_utf16_lossy(&buf[..len as usize]);
    let file = path.rsplit('\\').next().unwrap_or(&path);
    Some(file.strip_suffix(".exe").or_else(|| file.strip_suffix(".EXE")).unwrap_or(file).to_string())
}

fn describe(hwnd: HWND, active: bool) -> Window {
    let mut pid = 0u32;
    // SAFETY: hwnd is a window handle; pid is written.
    unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
    let mut rect = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    // SAFETY: hwnd is a window handle; rect is written.
    let geometry = (unsafe { GetWindowRect(hwnd, &mut rect) } != 0).then(|| Geometry {
        x: rect.left,
        y: rect.top,
        width: (rect.right - rect.left).max(0) as u32,
        height: (rect.bottom - rect.top).max(0) as u32,
    });
    // SAFETY: hwnd is a window handle.
    let maximized = unsafe { IsZoomed(hwnd) } != 0;
    let minimized = unsafe { IsIconic(hwnd) } != 0;
    let app_id = program(pid).unwrap_or_default();
    Window {
        id: Some(format!("0x{:x}", hwnd as usize)),
        title: title(hwnd),
        app_name: (!app_id.is_empty()).then(|| app_id.clone()),
        app_id,
        wm_class: None,
        pid: (pid != 0).then_some(pid),
        backend: Backend::Windows,
        active,
        geometry,
        workspace: None,
        monitor: None,
        fullscreen: false,
        maximized,
        minimized,
    }
}
