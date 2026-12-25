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

/// Window position and size in desktop coordinates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Geometry {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

/// A window, as one backend sees it.
///
/// New fields may come in minor releases, so code outside this crate
/// reads a `Window` but cannot build one.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Window {
    /// Stable backend-specific window identifier, when available.
    pub id: Option<String>,
    /// "" when unknown.
    pub title: String,
    /// The Wayland app id, or the X11 / GNOME WM class.
    pub app_id: String,
    /// The window class (e.g. KWin resourceClass, X11 / GNOME WM_CLASS),
    /// when reported by the backend.
    pub wm_class: Option<String>,
    /// Friendly display name (e.g. from `.desktop` Name or macOS localizedName).
    pub app_name: Option<String>,
    /// None when the backend gives none (wlroots).
    pub pid: Option<u32>,
    pub backend: Backend,
    pub active: bool,
    pub geometry: Option<Geometry>,
    pub workspace: Option<String>,
    pub monitor: Option<String>,
    pub fullscreen: bool,
    pub maximized: bool,
    pub minimized: bool,
}

impl Window {
    /// True if `other` is the same window with the same title (ignoring
    /// geometry, monitor, workspace, and state changes). Used by `watch`.
    pub fn same_focus(&self, other: &Window) -> bool {
        self.id == other.id
            && self.app_id == other.app_id
            && self.pid == other.pid
            && self.title == other.title
    }
}

/// A process: for a window's pid, see [`foreground`].
///
/// Like [`Window`], it may gain fields in minor releases.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Process {
    pub pid: u32,
    /// Short name, e.g. "nvim".
    pub name: String,
    /// The command line, one item per argument.
    pub command: Vec<String>,
    /// The executable path, None if it cannot be read.
    pub exe: Option<PathBuf>,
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
    #[cfg(all(free_unix, feature = "host-wayland"))]
    pub unsafe fn attach_wayland(&mut self, display: *mut std::ffi::c_void) -> bool {
        unsafe { self.inner.attach_wayland(display) }
    }

    /// Forgets a host connection added with `attach_wayland`.
    #[cfg(all(free_unix, feature = "host-wayland"))]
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
    pub fn watch(&mut self, interval: Duration, f: impl FnMut(&Window) -> bool) {
        watch_loop(self, interval, Wininfo::active, Wininfo::wait, f);
    }

    /// Blocks until a backend has news (Wayland events), or `timeout`
    /// passes. Returns true if woken early by an event, false on timeout.
    /// For writing a watch loop of your own; see [`Wininfo::watch`].
    pub fn wait(&mut self, timeout: Duration) -> bool {
        #[cfg(has_platform)]
        return self.inner.wait(timeout);
        #[cfg(not(has_platform))]
        {
            std::thread::sleep(timeout);
            false
        }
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

fn watch_loop<S>(
    state: &mut S,
    interval: Duration,
    mut poll_active: impl FnMut(&mut S) -> Option<Window>,
    mut wait: impl FnMut(&mut S, Duration) -> bool,
    mut on_change: impl FnMut(&Window) -> bool,
) {
    let mut last: Option<Window> = None;
    loop {
        if let Some(now) = poll_active(state)
            && !last.as_ref().is_some_and(|prev| prev.same_focus(&now))
        {
            if !on_change(&now) {
                return;
            }
            last = Some(now);
        }
        let _ = wait(state, interval);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn win(app_id: &str, title: &str) -> Window {
        Window {
            id: Some("1".to_string()),
            title: title.to_string(),
            app_id: app_id.to_string(),
            wm_class: None,
            app_name: None,
            pid: Some(42),
            backend: Backend::Kde,
            active: true,
            geometry: None,
            workspace: None,
            monitor: None,
            fullscreen: false,
            maximized: false,
            minimized: false,
        }
    }

    #[test]
    fn watch_deduplicates_and_stops_on_false() {
        let mut seq = vec![
            Some(win("kitty", "a")),
            Some(win("kitty", "a")), // duplicate, skipped
            None,                    // transient None, skipped
            Some(win("kitty", "b")), // title change, emitted
            Some(win("firefox", "b")),
            Some(win("kitty", "c")), // never reached
        ]
        .into_iter();
        let mut seen = Vec::new();
        let mut waits = 0;

        watch_loop(
            &mut seq,
            Duration::from_millis(100),
            |s| s.next().flatten(),
            |_, _| {
                waits += 1;
                true
            },
            |w| {
                seen.push((w.app_id.clone(), w.title.clone()));
                seen.len() < 3
            },
        );

        assert_eq!(
            seen,
            vec![
                ("kitty".into(), "a".into()),
                ("kitty".into(), "b".into()),
                ("firefox".into(), "b".into()),
            ]
        );
        assert_eq!(waits, 4);
    }

    #[test]
    fn watch_ignores_geometry_changes() {
        let mut a = win("kitty", "a");
        a.geometry = Some(Geometry { x: 0, y: 0, width: 800, height: 600 });
        let mut moved = a.clone();
        moved.geometry = Some(Geometry { x: 200, y: 100, width: 800, height: 600 });
        let b = win("kitty", "b");

        let mut seq = vec![Some(a), Some(moved), Some(b)].into_iter();
        let mut titles = Vec::new();
        watch_loop(
            &mut seq,
            Duration::from_millis(10),
            |s| s.next().flatten(),
            |_, _| true,
            |w| {
                titles.push(w.title.clone());
                titles.len() < 2
            },
        );
        assert_eq!(titles, vec!["a", "b"]);
    }
}
