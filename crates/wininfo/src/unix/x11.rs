//! X11: the EWMH properties every X11 window manager sets.
//! _NET_ACTIVE_WINDOW and _NET_CLIENT_LIST on the root window, then each
//! window's _NET_WM_NAME (or WM_NAME), WM_CLASS, and _NET_WM_PID.

use x11rb::connection::Connection;
use x11rb::protocol::xproto::{Atom, AtomEnum, ConnectionExt, Window as XWindow};
use x11rb::rust_connection::RustConnection;

use crate::{Backend, Window};

#[derive(Default)]
pub(crate) struct X11 {
    conn: Option<(RustConnection, XWindow)>,
    tried: bool,
}

impl X11 {
    fn conn(&mut self) -> Option<&(RustConnection, XWindow)> {
        if self.conn.is_none() && !self.tried {
            self.tried = true;
            if let Ok((conn, screen)) = x11rb::connect(None) {
                let root = conn.setup().roots[screen].root;
                self.conn = Some((conn, root));
            }
        }
        self.conn.as_ref()
    }

    pub fn active(&mut self) -> Option<Window> {
        let (conn, root) = self.conn()?;
        let active = active_window(conn, *root)?;
        let mut win = describe(conn, active);
        win.active = true;
        Some(win)
    }

    pub fn list(&mut self) -> Option<Vec<Window>> {
        let (conn, root) = self.conn()?;
        let clients = property(conn, *root, atom(conn, b"_NET_CLIENT_LIST")?, AtomEnum::WINDOW.into())?;
        let active = active_window(conn, *root);
        Some(
            values32(&clients)
                .map(|id| {
                    let mut win = describe(conn, id);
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

fn active_window(conn: &RustConnection, root: XWindow) -> Option<XWindow> {
    let value = property(conn, root, atom(conn, b"_NET_ACTIVE_WINDOW")?, AtomEnum::WINDOW.into())?;
    values32(&value).next().filter(|&w| w != 0)
}

fn describe(conn: &RustConnection, window: XWindow) -> Window {
    let utf8 = atom(conn, b"UTF8_STRING");
    let title = atom(conn, b"_NET_WM_NAME")
        .zip(utf8)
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
    let pid = atom(conn, b"_NET_WM_PID")
        .and_then(|a| property(conn, window, a, AtomEnum::CARDINAL.into()))
        .and_then(|v| values32(&v).next())
        .filter(|&p| p > 0);
    Window { title, app_id, pid, backend: Backend::X11, active: false }
}
