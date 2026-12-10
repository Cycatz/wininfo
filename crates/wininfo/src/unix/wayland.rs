//! KDE Plasma (org_kde_plasma_window_management) and the wlroots family
//! (zwlr_foreign_toplevel_manager_v1), on our own connection or a host's.

use std::collections::HashMap;
use std::os::fd::AsFd;
use std::time::Duration;

use wayland_backend::client::{Backend as WlBackend, ObjectId};
use wayland_client::protocol::wl_registry;
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle, event_created_child};
use wayland_protocols_plasma::plasma_window_management::client::{
    org_kde_plasma_window, org_kde_plasma_window_management,
};
use wayland_protocols_wlr::foreign_toplevel::v1::client::{
    zwlr_foreign_toplevel_handle_v1, zwlr_foreign_toplevel_manager_v1,
};

use crate::{Backend, Backends, Window};

/// window_with_uuid needs version 13; 17 is what fcitx itself binds.
const KDE_MIN: u32 = 13;
const KDE_MAX: u32 = 17;
const WLR_MAX: u32 = 3;

#[derive(Default)]
struct Win {
    title: String,
    app_id: String,
    pid: Option<u32>,
    active: bool,
}

struct State {
    backends: Backends,
    kde: Option<org_kde_plasma_window_management::OrgKdePlasmaWindowManagement>,
    wlr: Option<zwlr_foreign_toplevel_manager_v1::ZwlrForeignToplevelManagerV1>,
    /// Keyed by the window object; the backend says which protocol.
    windows: HashMap<ObjectId, (Backend, Win)>,
}

pub(crate) struct WaylandConn {
    conn: Connection,
    queue: EventQueue<State>,
    state: State,
    /// We connected: we may read the socket and block. A host's connection
    /// is only dispatched, never read, so the host's events are not held up.
    owned: bool,
}

impl WaylandConn {
    pub fn connect(backends: Backends) -> Option<WaylandConn> {
        let conn = Connection::connect_to_env().ok()?;
        let mut w = WaylandConn::setup(conn, backends, true);
        // Globals, then the windows, then each window's details.
        for _ in 0..3 {
            w.queue.roundtrip(&mut w.state).ok()?;
        }
        Some(w)
    }

    pub unsafe fn from_host(display: *mut std::ffi::c_void, backends: Backends) -> Option<WaylandConn> {
        if display.is_null() {
            return None;
        }
        let backend = unsafe { WlBackend::from_foreign_display(display.cast()) };
        let w = WaylandConn::setup(Connection::from_backend(backend), backends, false);
        let _ = w.conn.flush();
        Some(w)
    }

    fn setup(conn: Connection, backends: Backends, owned: bool) -> WaylandConn {
        let queue = conn.new_event_queue();
        let qh = queue.handle();
        conn.display().get_registry(&qh, ());
        WaylandConn {
            conn,
            queue,
            state: State { backends, kde: None, wlr: None, windows: HashMap::new() },
            owned,
        }
    }

    pub fn display_ptr(&self) -> *mut std::ffi::c_void {
        self.conn.backend().display_ptr().cast()
    }

    pub fn owned(&self) -> bool {
        self.owned
    }

    pub fn has_backend(&self) -> bool {
        self.state.kde.is_some() || self.state.wlr.is_some()
    }

    /// Applies events already read, without blocking.
    pub fn dispatch(&mut self) {
        let _ = self.queue.dispatch_pending(&mut self.state);
        let _ = self.conn.flush();
    }

    /// Our own connection: ask the compositor now (new windows first, then
    /// their details). A host's: apply what the host has read.
    pub fn refresh(&mut self) {
        if self.owned {
            let _ = self.queue.roundtrip(&mut self.state);
            let _ = self.queue.roundtrip(&mut self.state);
        } else {
            self.dispatch();
        }
    }

    /// Blocks until the compositor sends something, or `timeout` passes.
    pub fn wait(&mut self, timeout: Duration) {
        let _ = self.conn.flush();
        let Some(guard) = self.queue.prepare_read() else {
            return; // events are already waiting
        };
        let fd = guard.connection_fd();
        let mut pfd = libc::pollfd { fd: std::os::fd::AsRawFd::as_raw_fd(&fd.as_fd()), events: libc::POLLIN, revents: 0 };
        let ms = timeout.as_millis().min(i32::MAX as u128) as i32;
        // SAFETY: one valid pollfd for the duration of the call.
        let ready = unsafe { libc::poll(&mut pfd, 1, ms) };
        if ready > 0 {
            let _ = guard.read();
        }
        let _ = self.queue.dispatch_pending(&mut self.state);
    }

    fn window(&self, (backend, w): &(Backend, Win)) -> Window {
        Window {
            title: w.title.clone(),
            app_id: w.app_id.clone(),
            pid: w.pid,
            backend: *backend,
            active: w.active,
        }
    }

    pub fn active(&self) -> Option<Window> {
        self.state.windows.values().find(|(_, w)| w.active).map(|entry| self.window(entry))
    }

    pub fn list(&self) -> Vec<Window> {
        self.state.windows.values().map(|entry| self.window(entry)).collect()
    }
}

impl Drop for WaylandConn {
    fn drop(&mut self) {
        // Ask the compositor to stop sending; the host's display stays up.
        for id in self.state.windows.keys() {
            if let Ok(w) = org_kde_plasma_window::OrgKdePlasmaWindow::from_id(&self.conn, id.clone()) {
                if w.version() >= 4 {
                    w.destroy();
                }
            } else if let Ok(h) =
                zwlr_foreign_toplevel_handle_v1::ZwlrForeignToplevelHandleV1::from_id(&self.conn, id.clone())
            {
                h.destroy();
            }
        }
        if let Some(wlr) = &self.state.wlr {
            wlr.stop();
        }
        let _ = self.conn.flush();
    }
}

impl Dispatch<wl_registry::WlRegistry, ()> for State {
    fn event(
        state: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        let wl_registry::Event::Global { name, interface, version } = event else {
            return;
        };
        if interface == org_kde_plasma_window_management::OrgKdePlasmaWindowManagement::interface().name
            && state.backends.contains(Backend::Kde)
            && state.kde.is_none()
            && version >= KDE_MIN
        {
            state.kde = Some(registry.bind(name, version.min(KDE_MAX), qh, ()));
        } else if interface == zwlr_foreign_toplevel_manager_v1::ZwlrForeignToplevelManagerV1::interface().name
            && state.backends.contains(Backend::Wlr)
            && state.wlr.is_none()
        {
            state.wlr = Some(registry.bind(name, version.min(WLR_MAX), qh, ()));
        }
    }
}

// ---- KDE ----

impl Dispatch<org_kde_plasma_window_management::OrgKdePlasmaWindowManagement, ()> for State {
    fn event(
        state: &mut Self,
        manager: &org_kde_plasma_window_management::OrgKdePlasmaWindowManagement,
        event: org_kde_plasma_window_management::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let org_kde_plasma_window_management::Event::WindowWithUuid { uuid, .. } = event {
            let window = manager.get_window_by_uuid(uuid, qh, ());
            state.windows.insert(window.id(), (Backend::Kde, Win::default()));
        }
    }
}

impl Dispatch<org_kde_plasma_window::OrgKdePlasmaWindow, ()> for State {
    fn event(
        state: &mut Self,
        window: &org_kde_plasma_window::OrgKdePlasmaWindow,
        event: org_kde_plasma_window::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use org_kde_plasma_window::Event;
        if let Event::Unmapped = event {
            state.windows.remove(&window.id());
            if window.version() >= 4 {
                window.destroy();
            }
            return;
        }
        let Some((_, win)) = state.windows.get_mut(&window.id()) else {
            return;
        };
        match event {
            Event::TitleChanged { title } => win.title = title,
            Event::AppIdChanged { app_id } => win.app_id = app_id,
            Event::PidChanged { pid } => win.pid = Some(pid),
            Event::StateChanged { flags } => {
                win.active = flags & (org_kde_plasma_window_management::State::Active as u32) != 0
            }
            _ => {}
        }
    }
}

// ---- wlroots ----

impl Dispatch<zwlr_foreign_toplevel_manager_v1::ZwlrForeignToplevelManagerV1, ()> for State {
    fn event(
        state: &mut Self,
        _: &zwlr_foreign_toplevel_manager_v1::ZwlrForeignToplevelManagerV1,
        event: zwlr_foreign_toplevel_manager_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            zwlr_foreign_toplevel_manager_v1::Event::Toplevel { toplevel } => {
                state.windows.insert(toplevel.id(), (Backend::Wlr, Win::default()));
            }
            zwlr_foreign_toplevel_manager_v1::Event::Finished => state.wlr = None,
            _ => {}
        }
    }

    event_created_child!(State, zwlr_foreign_toplevel_manager_v1::ZwlrForeignToplevelManagerV1, [
        zwlr_foreign_toplevel_manager_v1::EVT_TOPLEVEL_OPCODE => (zwlr_foreign_toplevel_handle_v1::ZwlrForeignToplevelHandleV1, ()),
    ]);
}

impl Dispatch<zwlr_foreign_toplevel_handle_v1::ZwlrForeignToplevelHandleV1, ()> for State {
    fn event(
        state: &mut Self,
        handle: &zwlr_foreign_toplevel_handle_v1::ZwlrForeignToplevelHandleV1,
        event: zwlr_foreign_toplevel_handle_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use zwlr_foreign_toplevel_handle_v1::Event;
        if let Event::Closed = event {
            state.windows.remove(&handle.id());
            handle.destroy();
            return;
        }
        let Some((_, win)) = state.windows.get_mut(&handle.id()) else {
            return;
        };
        match event {
            Event::Title { title } => win.title = title,
            Event::AppId { app_id } => win.app_id = app_id,
            Event::State { state } => {
                let activated = zwlr_foreign_toplevel_handle_v1::State::Activated as u32;
                win.active = state.as_chunks::<4>().0.iter().any(|c| u32::from_ne_bytes(*c) == activated);
            }
            _ => {}
        }
    }
}
