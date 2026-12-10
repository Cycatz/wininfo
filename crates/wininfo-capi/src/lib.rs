//! The C API in include/wininfo.h. Every function catches Rust panics, so
//! a bug here returns an error instead of taking the host process down.

#![allow(non_camel_case_types)]
#![allow(clippy::missing_safety_doc)] // the header documents each function

use std::ffi::{CString, c_char, c_int, c_uint, c_void};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr;
use std::time::Duration;

use wininfo_core::{Backend, Backends, Process, Window, Wininfo};

pub struct wininfo {
    inner: Wininfo,
    backends: CString,
}

#[repr(C)]
pub struct wininfo_geometry {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub valid: c_int,
}

#[repr(C)]
pub struct wininfo_window {
    pub id: *mut c_char,
    pub title: *mut c_char,
    pub app_id: *mut c_char,
    pub app_name: *mut c_char,
    pub pid: i32,
    pub backend: *const c_char,
    pub active: c_int,
    pub geometry: wininfo_geometry,
    pub workspace: *mut c_char,
    pub monitor: *mut c_char,
    pub fullscreen: c_int,
    pub maximized: c_int,
    pub minimized: c_int,
}

#[repr(C)]
pub struct wininfo_process {
    pub pid: i32,
    pub name: *mut c_char,
    pub command: *mut c_char,
    pub argv: *mut *mut c_char,
    pub argc: usize,
    pub exe: *mut c_char,
    pub cwd: *mut c_char,
}

pub type wininfo_watch_fn = Option<unsafe extern "C" fn(*const wininfo_window, *mut c_void) -> c_int>;

const BITS: [(c_uint, Backend); 6] = [
    (1 << 0, Backend::Kde),
    (1 << 1, Backend::Wlr),
    (1 << 2, Backend::Gnome),
    (1 << 3, Backend::X11),
    (1 << 4, Backend::Macos),
    (1 << 5, Backend::Windows),
];

fn guard<T>(fallback: T, f: impl FnOnce() -> T) -> T {
    catch_unwind(AssertUnwindSafe(f)).unwrap_or(fallback)
}

/// A C string; inner NULs (never expected) end it early.
fn c_string(s: &str) -> *mut c_char {
    let end = s.find('\0').unwrap_or(s.len());
    CString::new(&s[..end]).unwrap_or_default().into_raw()
}

unsafe fn free_string(p: &mut *mut c_char) {
    if !p.is_null() {
        // SAFETY: every string we hand out comes from CString::into_raw.
        drop(unsafe { CString::from_raw(*p) });
        *p = ptr::null_mut();
    }
}

fn backend_name(b: Backend) -> *const c_char {
    let name: &'static [u8] = match b {
        Backend::Kde => b"kde\0",
        Backend::Wlr => b"wlr\0",
        Backend::Gnome => b"gnome\0",
        Backend::X11 => b"x11\0",
        Backend::Macos => b"macos\0",
        Backend::Windows => b"windows\0",
    };
    name.as_ptr().cast()
}

fn to_c(w: &Window) -> wininfo_window {
    let geometry = match w.geometry {
        Some(g) => wininfo_geometry { x: g.x, y: g.y, width: g.width, height: g.height, valid: 1 },
        None => wininfo_geometry { x: 0, y: 0, width: 0, height: 0, valid: 0 },
    };
    wininfo_window {
        id: c_string(w.id.as_deref().unwrap_or("")),
        title: c_string(&w.title),
        app_id: c_string(&w.app_id),
        app_name: c_string(w.app_name.as_deref().unwrap_or("")),
        pid: w.pid.map_or(0, |p| p as i32),
        backend: backend_name(w.backend),
        active: w.active as c_int,
        geometry,
        workspace: c_string(w.workspace.as_deref().unwrap_or("")),
        monitor: c_string(w.monitor.as_deref().unwrap_or("")),
        fullscreen: w.fullscreen as c_int,
        maximized: w.maximized as c_int,
        minimized: w.minimized as c_int,
    }
}

fn empty_window() -> wininfo_window {
    wininfo_window {
        id: ptr::null_mut(),
        title: ptr::null_mut(),
        app_id: ptr::null_mut(),
        app_name: ptr::null_mut(),
        pid: 0,
        backend: ptr::null(),
        active: 0,
        geometry: wininfo_geometry { x: 0, y: 0, width: 0, height: 0, valid: 0 },
        workspace: ptr::null_mut(),
        monitor: ptr::null_mut(),
        fullscreen: 0,
        maximized: 0,
        minimized: 0,
    }
}

fn boxed(inner: Wininfo) -> *mut wininfo {
    Box::into_raw(Box::new(wininfo { inner, backends: CString::default() }))
}

#[unsafe(no_mangle)]
pub extern "C" fn wininfo_new() -> *mut wininfo {
    guard(ptr::null_mut(), || boxed(Wininfo::new()))
}

#[unsafe(no_mangle)]
pub extern "C" fn wininfo_new_with(backends: c_uint) -> *mut wininfo {
    guard(ptr::null_mut(), || {
        let set: Backends = BITS.iter().filter(|(bit, _)| backends & bit != 0).map(|(_, b)| *b).collect();
        boxed(Wininfo::with_backends(set))
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn wininfo_new_empty() -> *mut wininfo {
    guard(ptr::null_mut(), || boxed(Wininfo::for_host()))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wininfo_attach_wayland(wi: *mut wininfo, display: *mut c_void) -> c_int {
    // SAFETY: the caller passes a handle from wininfo_new*.
    let Some(wi) = (unsafe { wi.as_mut() }) else { return -1 };
    guard(-1, || {
        #[cfg(all(unix, not(target_vendor = "apple"), not(target_os = "android")))]
        // SAFETY: the caller promises a live wl_display.
        if unsafe { wi.inner.attach_wayland(display) } {
            return 0;
        }
        let _ = (&wi, display);
        -1
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wininfo_detach_wayland(wi: *mut wininfo, display: *mut c_void) {
    // SAFETY: as above.
    let Some(wi) = (unsafe { wi.as_mut() }) else { return };
    guard((), || {
        #[cfg(all(unix, not(target_vendor = "apple"), not(target_os = "android")))]
        wi.inner.detach_wayland(display);
        let _ = (&wi, display);
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wininfo_dispatch(wi: *mut wininfo) {
    // SAFETY: as above.
    if let Some(wi) = unsafe { wi.as_mut() } {
        guard((), || wi.inner.dispatch());
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wininfo_active(wi: *mut wininfo, out: *mut wininfo_window) -> c_int {
    // SAFETY: the caller passes a handle and a place to write.
    let (Some(wi), Some(out)) = (unsafe { wi.as_mut() }, unsafe { out.as_mut() }) else { return -1 };
    *out = empty_window();
    guard(-1, || match wi.inner.active() {
        Some(w) => {
            *out = to_c(&w);
            0
        }
        None => -1,
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wininfo_window_clear(window: *mut wininfo_window) {
    // SAFETY: a window filled by this library, or zeroed.
    let Some(w) = (unsafe { window.as_mut() }) else { return };
    unsafe {
        free_string(&mut w.id);
        free_string(&mut w.title);
        free_string(&mut w.app_id);
        free_string(&mut w.app_name);
        free_string(&mut w.workspace);
        free_string(&mut w.monitor);
    }
    w.backend = ptr::null();
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wininfo_list(wi: *mut wininfo, windows: *mut *mut wininfo_window, count: *mut usize) -> c_int {
    // SAFETY: the caller passes a handle and two places to write.
    let (Some(wi), Some(windows), Some(count)) =
        (unsafe { wi.as_mut() }, unsafe { windows.as_mut() }, unsafe { count.as_mut() })
    else {
        return -1;
    };
    *windows = ptr::null_mut();
    *count = 0;
    guard(-1, || {
        let Some(list) = wi.inner.list() else { return -1 };
        let c: Box<[wininfo_window]> = list.iter().map(to_c).collect();
        *count = c.len();
        *windows = Box::into_raw(c).cast();
        0
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wininfo_list_free(windows: *mut wininfo_window, count: usize) {
    if windows.is_null() {
        return;
    }
    // SAFETY: the array and its length come from wininfo_list.
    let mut list = unsafe { Box::from_raw(ptr::slice_from_raw_parts_mut(windows, count)) };
    for w in list.iter_mut() {
        unsafe { wininfo_window_clear(w) };
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wininfo_watch(
    wi: *mut wininfo,
    interval_ms: c_int,
    f: wininfo_watch_fn,
    data: *mut c_void,
) -> c_int {
    // SAFETY: the caller passes a handle.
    let (Some(wi), Some(f)) = (unsafe { wi.as_mut() }, f) else { return -1 };
    let ms = if interval_ms > 0 { interval_ms as u64 } else { 2000 };
    guard(-1, || {
        let mut result = 0;
        wi.inner.watch(Duration::from_millis(ms), |w| {
            let mut c = to_c(w);
            // SAFETY: the caller's callback, with its own data.
            result = unsafe { f(&c, data) };
            unsafe { wininfo_window_clear(&mut c) };
            result == 0
        });
        result
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wininfo_backends(wi: *mut wininfo) -> *const c_char {
    // SAFETY: the caller passes a handle.
    let Some(wi) = (unsafe { wi.as_mut() }) else { return c"".as_ptr() };
    guard(c"".as_ptr(), || {
        let names: Vec<&str> = wi.inner.backends_seen().iter().map(|b| b.name()).collect();
        wi.backends = CString::new(names.join(",")).unwrap_or_default();
        wi.backends.as_ptr()
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wininfo_free(wi: *mut wininfo) {
    if !wi.is_null() {
        // SAFETY: from wininfo_new*; freed once.
        guard((), || drop(unsafe { Box::from_raw(wi) }));
    }
}

fn fill(out: &mut wininfo_process, p: Option<Process>) -> c_int {
    match p {
        Some(p) => {
            let argv_slice: Box<[*mut c_char]> = p.command.iter().map(|a| c_string(a)).collect();
            let argc = argv_slice.len();
            let argv = if argc > 0 { Box::into_raw(argv_slice).cast() } else { ptr::null_mut() };
            *out = wininfo_process {
                pid: p.pid as i32,
                name: c_string(&p.name),
                command: c_string(&p.command.join(" ")),
                argv,
                argc,
                exe: c_string(&p.exe.map(|e| e.display().to_string()).unwrap_or_default()),
                cwd: c_string(&p.cwd.map(|c| c.display().to_string()).unwrap_or_default()),
            };
            0
        }
        None => -1,
    }
}

fn empty_process() -> wininfo_process {
    wininfo_process {
        pid: 0,
        name: ptr::null_mut(),
        command: ptr::null_mut(),
        argv: ptr::null_mut(),
        argc: 0,
        exe: ptr::null_mut(),
        cwd: ptr::null_mut(),
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wininfo_foreground(pid: i32, out: *mut wininfo_process) -> c_int {
    // SAFETY: a place to write.
    let Some(out) = (unsafe { out.as_mut() }) else { return -1 };
    *out = empty_process();
    if pid <= 0 {
        return -1;
    }
    guard(-1, || fill(out, wininfo_core::foreground(pid as u32)))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wininfo_process_info(pid: i32, out: *mut wininfo_process) -> c_int {
    // SAFETY: a place to write.
    let Some(out) = (unsafe { out.as_mut() }) else { return -1 };
    *out = empty_process();
    if pid <= 0 {
        return -1;
    }
    guard(-1, || fill(out, wininfo_core::process(pid as u32)))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn wininfo_process_clear(process: *mut wininfo_process) {
    // SAFETY: filled by this library, or zeroed.
    let Some(p) = (unsafe { process.as_mut() }) else { return };
    unsafe {
        free_string(&mut p.name);
        free_string(&mut p.command);
        if !p.argv.is_null() {
            let mut slice = Box::from_raw(ptr::slice_from_raw_parts_mut(p.argv, p.argc));
            for arg in slice.iter_mut() {
                free_string(arg);
            }
            p.argv = ptr::null_mut();
            p.argc = 0;
        }
        free_string(&mut p.exe);
        free_string(&mut p.cwd);
    }
}
