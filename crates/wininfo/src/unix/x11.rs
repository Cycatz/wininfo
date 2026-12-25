//! X11: the EWMH properties every X11 window manager sets.
//! _NET_ACTIVE_WINDOW and _NET_CLIENT_LIST on the root window, then each
//! window's _NET_WM_NAME (or WM_NAME), WM_CLASS, and _NET_WM_PID.

use x11rb::connection::Connection;
use x11rb::protocol::xproto::{Atom, AtomEnum, ConnectionExt, Window as XWindow};
use x11rb::rust_connection::RustConnection;

use crate::{Backend, Geometry, Window};

struct Atoms {
    utf8_string: Option<Atom>,
    active_window: Option<Atom>,
    client_list: Option<Atom>,
    wm_name: Option<Atom>,
    wm_pid: Option<Atom>,
    wm_desktop: Option<Atom>,
    wm_state: Option<Atom>,
    state_fullscreen: Option<Atom>,
    state_max_horz: Option<Atom>,
    state_max_vert: Option<Atom>,
    state_hidden: Option<Atom>,
}

impl Atoms {
    fn intern(conn: &RustConnection) -> Self {
        Self {
            utf8_string: atom(conn, b"UTF8_STRING"),
            active_window: atom(conn, b"_NET_ACTIVE_WINDOW"),
            client_list: atom(conn, b"_NET_CLIENT_LIST"),
            wm_name: atom(conn, b"_NET_WM_NAME"),
            wm_pid: atom(conn, b"_NET_WM_PID"),
            wm_desktop: atom(conn, b"_NET_WM_DESKTOP"),
            wm_state: atom(conn, b"_NET_WM_STATE"),
            state_fullscreen: atom(conn, b"_NET_WM_STATE_FULLSCREEN"),
            state_max_horz: atom(conn, b"_NET_WM_STATE_MAXIMIZED_HORZ"),
            state_max_vert: atom(conn, b"_NET_WM_STATE_MAXIMIZED_VERT"),
            state_hidden: atom(conn, b"_NET_WM_STATE_HIDDEN"),
        }
    }
}

#[derive(Default)]
pub(crate) struct X11 {
    conn: Option<(RustConnection, XWindow, Atoms)>,
    tried: bool,
}

impl X11 {
    fn conn(&mut self) -> Option<&(RustConnection, XWindow, Atoms)> {
        if self.conn.is_none() && !self.tried {
            self.tried = true;
            if let Ok((conn, screen)) = x11rb::connect(None) {
                let root = conn.setup().roots[screen].root;
                let atoms = Atoms::intern(&conn);
                self.conn = Some((conn, root, atoms));
            }
        }
        self.conn.as_ref()
    }

    pub fn active(&mut self) -> Option<Window> {
        let (conn, root, atoms) = self.conn()?;
        let active = active_window(conn, *root, atoms)?;
        let mut win = describe(conn, *root, atoms, active);
        win.active = true;
        Some(win)
    }

    pub fn list(&mut self) -> Option<Vec<Window>> {
        let (conn, root, atoms) = self.conn()?;
        let clients = property(conn, *root, atoms.client_list?, AtomEnum::WINDOW.into())?;
        let active = active_window(conn, *root, atoms);
        Some(
            values32(&clients)
                .map(|id| {
                    let mut win = describe(conn, *root, atoms, id);
                    win.active = Some(id) == active;
                    win
                })
                .collect(),
        )
    }
}

fn atom(conn: &RustConnection, name: &[u8]) -> Option<Atom> {
    Some(conn.intern_atom(false, name).ok()?.reply().ok()?.atom)
}

fn property(conn: &RustConnection, window: XWindow, prop: Atom, kind: Atom) -> Option<Vec<u8>> {
    let reply = conn.get_property(false, window, prop, kind, 0, 4096).ok()?.reply().ok()?;
    (!reply.value.is_empty()).then_some(reply.value)
}

fn values32(bytes: &[u8]) -> impl Iterator<Item = u32> + '_ {
    bytes.as_chunks::<4>().0.iter().map(|c| u32::from_ne_bytes(*c))
}

fn active_window(conn: &RustConnection, root: XWindow, atoms: &Atoms) -> Option<XWindow> {
    let value = property(conn, root, atoms.active_window?, AtomEnum::WINDOW.into())?;
    values32(&value).next().filter(|&w| w != 0)
}

fn describe(conn: &RustConnection, root: XWindow, atoms: &Atoms, window: XWindow) -> Window {
    let title = atoms
        .wm_name
        .zip(atoms.utf8_string)
        .and_then(|(name, utf8)| property(conn, window, name, utf8))
        .or_else(|| property(conn, window, AtomEnum::WM_NAME.into(), AtomEnum::STRING.into()))
        .map(|v| String::from_utf8_lossy(&v).into_owned())
        .unwrap_or_default();
    // WM_CLASS is "instance\0class\0": the class names the app.
    let app_id = property(conn, window, AtomEnum::WM_CLASS.into(), AtomEnum::STRING.into())
        .map(|v| {
            let parts: Vec<&[u8]> = v.split(|&b| b == 0).filter(|p| !p.is_empty()).collect();
            String::from_utf8_lossy(parts.get(1).or(parts.first()).copied().unwrap_or_default()).into_owned()
        })
        .unwrap_or_default();
    let pid = atoms
        .wm_pid
        .and_then(|a| property(conn, window, a, AtomEnum::CARDINAL.into()))
        .and_then(|v| values32(&v).next())
        .filter(|&p| p > 0);
    let geometry = conn.get_geometry(window).ok().and_then(|c| c.reply().ok()).map(|g| {
        let (x, y) = conn
            .translate_coordinates(window, root, 0, 0)
            .ok()
            .and_then(|c| c.reply().ok())
            .map_or((g.x as i32, g.y as i32), |t| (t.dst_x as i32, t.dst_y as i32));
        Geometry { x, y, width: g.width as u32, height: g.height as u32 }
    });
    let workspace = atoms
        .wm_desktop
        .and_then(|a| property(conn, window, a, AtomEnum::CARDINAL.into()))
        .and_then(|v| values32(&v).next())
        .filter(|&d| d != u32::MAX)
        .map(|d| d.to_string());
    let states: Vec<Atom> = atoms
        .wm_state
        .and_then(|a| property(conn, window, a, AtomEnum::ATOM.into()))
        .map(|v| values32(&v).collect())
        .unwrap_or_default();
    let has_state = |a: Option<Atom>| a.is_some_and(|a| states.contains(&a));
    let fullscreen = has_state(atoms.state_fullscreen);
    let maximized = has_state(atoms.state_max_horz) || has_state(atoms.state_max_vert);
    let minimized = has_state(atoms.state_hidden);
    Window {
        id: Some(format!("0x{window:x}")),
        title,
        wm_class: (!app_id.is_empty()).then(|| app_id.clone()),
        app_id,
        app_name: None,
        pid,
        backend: Backend::X11,
        active: false,
        geometry,
        workspace,
        monitor: None,
        fullscreen,
        maximized,
        minimized,
    }
}
