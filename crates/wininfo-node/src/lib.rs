//! The `wininfo` Node.js / Bun native addon. See index.d.ts.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use napi::bindgen_prelude::*;
use napi::threadsafe_function::ThreadsafeFunctionCallMode;
use napi_derive::napi;
use wininfo_core as core;

/// Window position and size in desktop coordinates.
#[napi(object)]
#[derive(Clone, Copy)]
pub struct Geometry {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

impl From<core::Geometry> for Geometry {
    fn from(g: core::Geometry) -> Self {
        Geometry { x: g.x, y: g.y, width: g.width, height: g.height }
    }
}

/// A window, as one backend sees it.
#[napi(object)]
#[derive(Clone)]
pub struct Window {
    pub id: Option<String>,
    pub title: String,
    pub app_id: String,
    pub app_name: Option<String>,
    pub pid: Option<u32>,
    pub backend: String,
    pub active: bool,
    pub geometry: Option<Geometry>,
    pub workspace: Option<String>,
    pub monitor: Option<String>,
    pub fullscreen: bool,
    pub maximized: bool,
    pub minimized: bool,
}

impl From<core::Window> for Window {
    fn from(w: core::Window) -> Self {
        Window {
            id: w.id,
            title: w.title,
            app_id: w.app_id,
            app_name: w.app_name,
            pid: w.pid,
            backend: w.backend.name().to_string(),
            active: w.active,
            geometry: w.geometry.map(Geometry::from),
            workspace: w.workspace,
            monitor: w.monitor,
            fullscreen: w.fullscreen,
            maximized: w.maximized,
            minimized: w.minimized,
        }
    }
}

/// A process: its name, command line, executable path, and working folder.
#[napi(object)]
#[derive(Clone)]
pub struct Process {
    pub pid: u32,
    pub name: String,
    pub command: Vec<String>,
    pub exe: Option<String>,
    pub cwd: Option<String>,
}

impl From<core::Process> for Process {
    fn from(p: core::Process) -> Self {
        Process {
            pid: p.pid,
            name: p.name,
            command: p.command,
            exe: p.exe.map(|e| e.to_string_lossy().into_owned()),
            cwd: p.cwd.map(|c| c.to_string_lossy().into_owned()),
        }
    }
}

fn parse_backends(names: Option<Vec<String>>) -> Result<Option<core::Backends>> {
    let Some(names) = names else { return Ok(None) };
    names
        .iter()
        .map(|n| {
            core::Backend::from_name(n).ok_or_else(|| {
                Error::new(
                    Status::InvalidArg,
                    format!("unknown backend {n:?}; use kde, wlr, gnome, x11, macos, windows"),
                )
            })
        })
        .collect::<Result<core::Backends>>()
        .map(Some)
}

/// Handle returned by `Wininfo.watch()`. Call `stop()` to end watching.
#[napi]
pub struct Watcher {
    stop_flag: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

#[napi]
impl Watcher {
    /// Stops watching for window changes.
    #[napi]
    pub fn stop(&mut self) {
        self.stop_flag.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

/// The active window, and every window, on this desktop.
///
/// Keep one and reuse it: it holds connections to the desktop.
#[napi]
pub struct Wininfo {
    inner: core::Wininfo,
    backends: Option<core::Backends>,
}

#[napi]
impl Wininfo {
    /// `backends`: only these, e.g. `["kde", "x11"]`. Naming backends also
    /// skips the session checks (X11 alone reads X11 even under Wayland).
    #[napi(constructor)]
    pub fn new(backends: Option<Vec<String>>) -> Result<Self> {
        let parsed = parse_backends(backends)?;
        let inner = match parsed {
            Some(set) => core::Wininfo::with_backends(set),
            None => core::Wininfo::new(),
        };
        Ok(Wininfo { inner, backends: parsed })
    }

    /// The active window, or null if no backend knows it.
    #[napi]
    pub fn active(&mut self) -> Option<Window> {
        self.inner.active().map(Window::from)
    }

    /// Every window the first working backend knows, or null.
    #[napi]
    pub fn list(&mut self) -> Option<Vec<Window>> {
        self.inner.list().map(|l| l.into_iter().map(Window::from).collect())
    }

    /// The backends that answered so far, e.g. `["kde"]`.
    #[napi]
    pub fn backends(&self) -> Vec<String> {
        self.inner.backends_seen().iter().map(|b| b.name().to_string()).collect()
    }

    /// Calls `callback` with the active window now, then each time it changes
    /// (another window, or a new title). Wayland wakes it at once; other
    /// backends are asked every `intervalMs` milliseconds (default 2000).
    #[napi]
    pub fn watch(&self, callback: Function<Window, ()>, interval_ms: Option<u32>) -> Result<Watcher> {
        let ms = interval_ms.unwrap_or(2000);
        if ms == 0 {
            return Err(Error::new(Status::InvalidArg, "intervalMs must be a positive integer"));
        }
        let interval = Duration::from_millis(ms as u64);
        let tsfn = callback.build_threadsafe_function().build()?;
        let stop_flag = Arc::new(AtomicBool::new(false));
        let stop = Arc::clone(&stop_flag);
        let backends = self.backends;

        let handle = thread::spawn(move || {
            let mut wi = match backends {
                Some(set) => core::Wininfo::with_backends(set),
                None => core::Wininfo::new(),
            };
            let step = interval.min(Duration::from_millis(200));
            let mut waited = Duration::ZERO;
            let mut check_now = true;
            let mut last: Option<core::Window> = None;

            while !stop.load(Ordering::Relaxed) {
                if check_now || waited >= interval {
                    check_now = false;
                    waited = Duration::ZERO;
                    if let Some(now) = wi.active()
                        && !last.as_ref().is_some_and(|prev| prev.same_focus(&now))
                    {
                        last = Some(now.clone());
                        let status = tsfn.call(Window::from(now), ThreadsafeFunctionCallMode::NonBlocking);
                        if status != Status::Ok {
                            break;
                        }
                    }
                }
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                if wi.wait(step) {
                    check_now = true;
                } else {
                    waited += step;
                }
            }
        });

        Ok(Watcher { stop_flag, handle: Some(handle) })
    }
}

/// The active window, with a fresh connection each call. For repeated
/// calls, keep a `new Wininfo()` instead.
#[napi]
pub fn active() -> Option<Window> {
    core::Wininfo::new().active().map(Window::from)
}

/// The process in front for a window's pid: for a terminal, the program
/// running in it, such as nvim. For any other pid, that process.
#[napi]
pub fn foreground(pid: u32) -> Option<Process> {
    core::foreground(pid).map(Process::from)
}

/// The facts for exactly this pid.
#[napi]
pub fn process(pid: u32) -> Option<Process> {
    core::process(pid).map(Process::from)
}
