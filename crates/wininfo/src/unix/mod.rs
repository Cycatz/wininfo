//! Linux and the BSDs (any Unix desktop that is not Apple's): Wayland
//! protocols first, then GNOME's extension, then X11.

mod gnome;
mod kwin_dbus;
mod wayland;
mod x11;

use std::time::Duration;

use crate::{Backend, Backends, Window};

pub(crate) struct Unix {
    backends: Backends,
    /// The caller chose the backends: skip the session checks.
    explicit: bool,
    waylands: Vec<wayland::WaylandConn>,
    kwin_dbus: kwin_dbus::KwinDbus,
    gnome: gnome::Gnome,
    x11: x11::X11,
    seen: Vec<Backend>,
}

fn env_has(name: &str) -> bool {
    std::env::var_os(name).is_some_and(|v| !v.is_empty())
}

fn is_x11_session() -> bool {
    match std::env::var("XDG_SESSION_TYPE") {
        Ok(kind) if kind == "x11" => true,
        // No Wayland at all: an X11 session without logind's variable.
        _ => !env_has("WAYLAND_DISPLAY") && env_has("DISPLAY"),
    }
}

fn is_kde() -> bool {
    std::env::var("XDG_CURRENT_DESKTOP").is_ok_and(|d| d.split(':').any(|p| p.eq_ignore_ascii_case("KDE")))
        || env_has("KDE_FULL_SESSION")
}

fn is_gnome() -> bool {
    std::env::var("XDG_CURRENT_DESKTOP").is_ok_and(|d| d.contains("GNOME"))
}

impl Unix {
    pub fn new(backends: Backends, explicit: bool, connect: bool) -> Unix {
        let mut unix = Unix {
            backends,
            explicit,
            waylands: Vec::new(),
            kwin_dbus: kwin_dbus::KwinDbus::default(),
            gnome: gnome::Gnome::default(),
            x11: x11::X11::default(),
            seen: Vec::new(),
        };
        let wants_wayland = backends.contains(Backend::Kde) || backends.contains(Backend::Wlr);
        if connect
            && wants_wayland
            && (env_has("WAYLAND_DISPLAY") || env_has("WAYLAND_SOCKET"))
            && let Some(conn) = wayland::WaylandConn::connect(backends)
        {
            unix.waylands.push(conn);
        }
        unix
    }

    pub unsafe fn attach_wayland(&mut self, display: *mut std::ffi::c_void) -> bool {
        match unsafe { wayland::WaylandConn::from_host(display, self.backends) } {
            Some(conn) => {
                self.waylands.push(conn);
                true
            }
            None => false,
        }
    }

    pub fn detach_wayland(&mut self, display: *mut std::ffi::c_void) {
        self.waylands.retain(|w| w.display_ptr() != display);
    }

    pub fn dispatch(&mut self) {
        for w in &mut self.waylands {
            w.dispatch();
        }
    }

    fn has_wayland_backend(&self) -> bool {
        self.waylands.iter().any(|w| w.has_backend())
    }

    /// Under Wayland, X11 sees only XWayland windows and would name the
    /// wrong window as active, so it is only used on X11 sessions, unless
    /// the caller asked for it.
    fn use_kwin_dbus(&self) -> bool {
        self.backends.contains(Backend::Kde)
            && !self.has_wayland_backend()
            && (self.explicit || is_kde())
    }

    fn use_gnome(&self) -> bool {
        self.backends.contains(Backend::Gnome)
            && !self.has_wayland_backend()
            && (self.explicit || is_gnome())
    }

    fn use_x11(&self) -> bool {
        self.backends.contains(Backend::X11)
            && !self.has_wayland_backend()
            && (self.explicit || is_x11_session())
    }

    fn note(&mut self, backend: Backend) {
        if !self.seen.contains(&backend) {
            self.seen.push(backend);
        }
    }

    pub fn active(&mut self) -> Option<Window> {
        for w in &mut self.waylands {
            w.refresh();
        }
        let found = self
            .waylands
            .iter()
            .find_map(|w| w.active())
            .or_else(|| self.use_kwin_dbus().then(|| self.kwin_dbus.active()).flatten())
            .or_else(|| self.use_gnome().then(|| self.gnome.active()).flatten())
            .or_else(|| self.use_x11().then(|| self.x11.active()).flatten());
        if let Some(win) = &found {
            self.note(win.backend);
        }
        found
    }

    pub fn list(&mut self) -> Option<Vec<Window>> {
        for w in &mut self.waylands {
            w.refresh();
        }
        let found = if self.has_wayland_backend() {
            Some(self.waylands.iter().flat_map(|w| w.list()).collect())
        } else if self.use_kwin_dbus() {
            self.kwin_dbus.list()
        } else if self.use_gnome() {
            self.gnome.list()
        } else if self.use_x11() {
            self.x11.list()
        } else {
            None
        };
        if let Some(first) = found.as_ref().and_then(|l: &Vec<Window>| l.first()) {
            self.note(first.backend);
        }
        found
    }

    pub fn wait(&mut self, interval: Duration) {
        if let Some(w) = self.waylands.iter_mut().find(|w| w.owned() && w.has_backend()) {
            w.wait(interval);
        } else {
            std::thread::sleep(interval);
        }
    }

    pub fn seen(&self) -> Vec<Backend> {
        self.seen.clone()
    }
}
