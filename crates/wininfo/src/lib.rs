//! Which window is active, on any desktop.
//!
//! ```no_run
//! let mut wi = wininfo::Wininfo::new();
//! if let Some(win) = wi.active() {
//!     println!("{}: {}", win.app_id, win.title);
//!     if let Some(fg) = win.pid.and_then(wininfo::foreground) {
//!         println!("in front: {} in {:?}", fg.name, fg.cwd);
//!     }
//! }
//! ```
//!
//! Backends on Linux and the BSDs: KDE Plasma (`org_kde_plasma_window_management`),
//! wlroots compositors (`zwlr_foreign_toplevel_manager_v1`, no pid), GNOME
//! (through the Focused Window D-Bus or Window Calls Shell extension), and
//! X11 (EWMH). On macOS: NSWorkspace and Quartz (titles need the Screen
//! Recording permission). On Windows: user32. The process part ([`foreground`], [`process`]) works with a
//! pid from anywhere.

use std::fmt;
use std::path::PathBuf;
use std::time::Duration;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(free_unix)]
mod unix;
#[cfg(windows)]
mod windows;

#[cfg(target_os = "macos")]
use macos::Platform;
#[cfg(free_unix)]
use unix::Unix as Platform;
#[cfg(windows)]
use windows::Platform;
mod process;

pub use process::{foreground, process};

/// Where the window information came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Backend {
    Kde,
    Wlr,
    Gnome,
    X11,
    Macos,
    Windows,
}

impl Backend {
    pub const ALL: [Backend; 6] =
        [Backend::Kde, Backend::Wlr, Backend::Gnome, Backend::X11, Backend::Macos, Backend::Windows];

    pub fn name(self) -> &'static str {
        match self {
            Backend::Kde => "kde",
            Backend::Wlr => "wlr",
            Backend::Gnome => "gnome",
            Backend::X11 => "x11",
            Backend::Macos => "macos",
            Backend::Windows => "windows",
        }
    }

    pub fn from_name(name: &str) -> Option<Backend> {
        Backend::ALL.into_iter().find(|b| b.name() == name)
    }

    fn bit(self) -> u8 {
        1 << self as u8
    }
}

impl fmt::Display for Backend {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// A set of backends, for [`Wininfo::with_backends`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Backends(u8);

impl Backends {
    pub const ALL: Backends = Backends(0b11_1111);

    pub fn none() -> Backends {
        Backends(0)
    }

    pub fn with(self, backend: Backend) -> Backends {
        Backends(self.0 | backend.bit())
    }

    pub fn contains(self, backend: Backend) -> bool {
        self.0 & backend.bit() != 0
    }

    pub fn is_empty(self) -> bool {
        self.0 == 0
    }
}

impl FromIterator<Backend> for Backends {
    fn from_iter<I: IntoIterator<Item = Backend>>(iter: I) -> Self {
        iter.into_iter().fold(Backends::none(), Backends::with)
    }
}

/// A window, as one backend sees it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Window {
    /// "" when unknown.
    pub title: String,
    /// The Wayland app id, or the X11 / GNOME WM class.
    pub app_id: String,
    /// None when the backend gives none (wlroots).
    pub pid: Option<u32>,
    pub backend: Backend,
    pub active: bool,
}

/// A process: for a window's pid, see [`foreground`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Process {
    pub pid: u32,
    /// Short name, e.g. "nvim".
    pub name: String,
    /// The command line, one item per argument.
    pub command: Vec<String>,
    /// The working folder, None if it cannot be read.
    pub cwd: Option<PathBuf>,
}

/// The active window, and every window, on this desktop.
///
/// Not `Sync`: use one `Wininfo` from one thread at a time.
pub struct Wininfo {
    #[cfg(has_platform)]
    inner: Platform,
}

impl Wininfo {
    /// Opens its own connections: Wayland (`WAYLAND_DISPLAY`), the session
    /// bus for GNOME, and X11 (`DISPLAY`) on X11 sessions.
    ///
    /// On KDE, KWin only lists windows for programs whose .desktop file
    /// has `X-KDE-Wayland-Interfaces=org_kde_plasma_window_management`.
    pub fn new() -> Wininfo {
        Wininfo::build(Backends::ALL, false, true)
    }

    /// Like [`Wininfo::new`], with only these backends. Naming backends
    /// also skips the session checks: X11 alone reads X11 even under
    /// Wayland, where it sees only XWayland windows.
    pub fn with_backends(backends: Backends) -> Wininfo {
        Wininfo::build(backends, backends != Backends::ALL, true)
    }

    /// For programs that hold a Wayland connection already, such as input
    /// methods: no Wayland connection of its own; add the host's with
    /// `attach_wayland`. GNOME and X11 still connect themselves.
    pub fn for_host() -> Wininfo {
        Wininfo::build(Backends::ALL, false, false)
    }

    fn build(backends: Backends, explicit: bool, connect: bool) -> Wininfo {
        #[cfg(has_platform)]
        {
            Wininfo { inner: Platform::new(backends, explicit, connect) }
        }
        #[cfg(not(has_platform))]
        {
            let _ = (backends, explicit, connect);
            Wininfo {}
        }
    }

    /// Uses a host's Wayland connection. The library binds its objects on
    /// a queue of its own and never reads the socket: the host's reads fill
    /// that queue, and [`Wininfo::dispatch`] or [`Wininfo::active`]
    /// process it.
    ///
    /// # Safety
    /// `display` must be a valid `wl_display *` that outlives this
    /// attachment: call `detach_wayland` before disconnecting it.
    #[cfg(free_unix)]
    pub unsafe fn attach_wayland(&mut self, display: *mut std::ffi::c_void) -> bool {
        unsafe { self.inner.attach_wayland(display) }
    }

    /// Forgets a host connection added with `attach_wayland`.
    #[cfg(free_unix)]
    pub fn detach_wayland(&mut self, display: *mut std::ffi::c_void) {
        self.inner.detach_wayland(display)
    }

    /// Processes events that arrived since the last call, without blocking.
    /// Hosts should call it now and then (on each key event, say), so
    /// window changes are applied as they come in.
    pub fn dispatch(&mut self) {
        #[cfg(has_platform)]
        self.inner.dispatch();
    }

    /// The active window, or None if no backend knows it.
    pub fn active(&mut self) -> Option<Window> {
        #[cfg(has_platform)]
        return self.inner.active();
        #[cfg(not(has_platform))]
        None
    }

    /// Every window the first working backend knows, the active one
    /// marked. GNOME lists all windows only with the Window Calls
    /// extension; with Focused Window D-Bus it lists the active one.
    pub fn list(&mut self) -> Option<Vec<Window>> {
        #[cfg(has_platform)]
        return self.inner.list();
        #[cfg(not(has_platform))]
        None
    }

    /// Calls `f` with the active window now and each time it changes
    /// (another window, or a new title), until `f` returns false. Wayland
    /// wakes on its own events; other backends are asked every `interval`.
    pub fn watch(&mut self, interval: Duration, mut f: impl FnMut(&Window) -> bool) {
        let mut last: Option<Window> = None;
        loop {
            if let Some(now) = self.active()
                && last.as_ref() != Some(&now)
            {
                if !f(&now) {
                    return;
                }
                last = Some(now);
            }
            self.wait(interval);
        }
    }

    /// Blocks until a backend has news (Wayland events), or `timeout`
    /// passes. For writing a watch loop of your own; see [`Wininfo::watch`].
    pub fn wait(&mut self, timeout: Duration) {
        #[cfg(has_platform)]
        self.inner.wait(timeout);
        #[cfg(not(has_platform))]
        std::thread::sleep(timeout);
    }

    /// The backends that answered so far, for diagnostics.
    pub fn backends_seen(&self) -> Vec<Backend> {
        #[cfg(has_platform)]
        return self.inner.seen();
        #[cfg(not(has_platform))]
        Vec::new()
    }
}

impl Default for Wininfo {
    fn default() -> Self {
        Wininfo::new()
    }
}
