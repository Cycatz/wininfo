//! Linux and the BSDs (any Unix desktop that is not Apple's): Wayland
//! protocols first, then GNOME's extension, then X11.

mod gnome;
mod kwin_dbus;
mod wayland;
mod x11;

use std::collections::HashMap;
use std::path::PathBuf;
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
    app_names: HashMap<String, Option<String>>,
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
            app_names: HashMap::new(),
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

    fn enrich(&mut self, win: &mut Window) {
        if win.app_name.is_none() && !win.app_id.is_empty() {
            let name = self
                .app_names
                .entry(win.app_id.clone())
                .or_insert_with(|| lookup_desktop_name(&win.app_id))
                .clone();
            win.app_name = name;
        }
    }

    pub fn active(&mut self) -> Option<Window> {
        for w in &mut self.waylands {
            w.refresh();
        }
        let mut found = self
            .waylands
            .iter()
            .find_map(|w| w.active())
            .or_else(|| self.use_kwin_dbus().then(|| self.kwin_dbus.active()).flatten())
            .or_else(|| self.use_gnome().then(|| self.gnome.active()).flatten())
            .or_else(|| self.use_x11().then(|| self.x11.active()).flatten());
        if let Some(win) = &mut found {
            self.enrich(win);
            self.note(win.backend);
        }
        found
    }

    pub fn list(&mut self) -> Option<Vec<Window>> {
        for w in &mut self.waylands {
            w.refresh();
        }
        let mut found = if self.has_wayland_backend() {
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
        if let Some(list) = &mut found {
            for win in list.iter_mut() {
                self.enrich(win);
            }
            if let Some(first) = list.first() {
                self.note(first.backend);
            }
        }
        found
    }

    pub fn wait(&mut self, interval: Duration) -> bool {
        if let Some(w) = self.waylands.iter_mut().find(|w| w.owned() && w.has_backend()) {
            w.wait(interval)
        } else if self.use_kwin_dbus() && self.kwin_dbus.is_live() {
            self.kwin_dbus.wait(interval)
        } else {
            std::thread::sleep(interval);
            false
        }
    }

    pub fn seen(&self) -> Vec<Backend> {
        self.seen.clone()
    }
}

/// Reads `Name=` from the matching `.desktop` file for `app_id` in XDG application directories.
fn lookup_desktop_name(app_id: &str) -> Option<String> {
    let mut dirs = Vec::new();
    if let Some(xdg) = std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()) {
        dirs.push(PathBuf::from(xdg).join("applications"));
    } else if let Some(home) = std::env::var_os("HOME") {
        dirs.push(PathBuf::from(home).join(".local/share/applications"));
    }
    if let Some(xdg_dirs) = std::env::var_os("XDG_DATA_DIRS").filter(|v| !v.is_empty()) {
        for d in std::env::split_paths(&xdg_dirs) {
            dirs.push(d.join("applications"));
        }
    } else {
        dirs.push(PathBuf::from("/usr/local/share/applications"));
        dirs.push(PathBuf::from("/usr/share/applications"));
    }

    let base = app_id.strip_suffix(".desktop").unwrap_or(app_id);
    let lower = base.to_ascii_lowercase();
    let candidates = if lower == base { vec![format!("{base}.desktop")] } else { vec![format!("{base}.desktop"), format!("{lower}.desktop")] };

    for dir in dirs {
        for file in &candidates {
            let Ok(text) = std::fs::read_to_string(dir.join(file)) else { continue };
            let mut in_entry = false;
            for line in text.lines() {
                let line = line.trim();
                if line.starts_with('[') {
                    in_entry = line == "[Desktop Entry]";
                } else if in_entry
                    && let Some(val) = line.strip_prefix("Name=")
                {
                    let name = val.trim();
                    if !name.is_empty() {
                        return Some(name.to_string());
                    }
                }
            }
        }
    }
    None
}
