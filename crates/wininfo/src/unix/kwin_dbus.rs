//! Fallback KDE backend using KWin's D-Bus scripting API (`org.kde.KWin /Scripting`).
//!
//! Used only when the native Wayland `org_kde_plasma_window_management` protocol
//! is unavailable (for example, when the caller has no `.desktop` file granting
//! that interface). Works on both KDE Plasma 5 and Plasma 6 without writing any
//! `.desktop` file.

use std::fs::OpenOptions;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::Deserialize;
use zbus::blocking::Connection;

use crate::{Backend, Geometry, Window};

const KWIN_DEST: &str = "org.kde.KWin";
const SCRIPTING_PATH: &str = "/Scripting";
const SCRIPTING_IFACE: &str = "org.kde.kwin.Scripting";
const SCRIPT_IFACE: &str = "org.kde.kwin.Script";
const REPLY_PATH: &str = "/wininfo";
const REPLY_IFACE: &str = "io.github.cycatz.wininfo.Reply";

static SEQ: AtomicU64 = AtomicU64::new(0);

struct Reply {
    tx: Arc<Mutex<Option<mpsc::Sender<String>>>>,
}

#[zbus::interface(name = "io.github.cycatz.wininfo.Reply")]
impl Reply {
    fn report(&self, payload: String) {
        if let Ok(mut guard) = self.tx.lock()
            && let Some(tx) = guard.take()
        {
            let _ = tx.send(payload);
        }
    }
}

#[derive(Default)]
pub(crate) struct KwinDbus {
    bus: Option<Connection>,
    tx: Arc<Mutex<Option<mpsc::Sender<String>>>>,
    tried: bool,
}

impl KwinDbus {
    fn bus(&mut self) -> Option<&Connection> {
        if self.bus.is_none() && !self.tried {
            self.tried = true;
            if let Ok(conn) = Connection::session() {
                let reply = Reply { tx: Arc::clone(&self.tx) };
                if conn.object_server().at(REPLY_PATH, reply).is_ok() {
                    self.bus = Some(conn);
                }
            }
        }
        self.bus.as_ref()
    }

    pub fn active(&mut self) -> Option<Window> {
        self.list()?.into_iter().find(|w| w.active)
    }

    pub fn list(&mut self) -> Option<Vec<Window>> {
        let payload = self.query()?;
        let wins = parse_list(&payload);
        (!wins.is_empty()).then_some(wins)
    }

    fn query(&mut self) -> Option<String> {
        let bus = self.bus()?.clone();
        let dest = bus.unique_name()?.as_str().to_owned();

        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        let plugin = format!("wininfo_{}_{}_{}", std::process::id(), id, nanos);
        let dir = std::env::var_os("XDG_RUNTIME_DIR")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        let script_path = dir.join(format!("{plugin}.js"));

        let script = format!(
            "(function() {{\n\
             var active = workspace.activeWindow || workspace.activeClient;\n\
             var list = workspace.windowList ? workspace.windowList() : (workspace.clientList ? workspace.clientList() : []);\n\
             var out = [];\n\
             for (var i = 0; i < list.length; i++) {{\n\
               var w = list[i];\n\
               if (!w || w.desktopWindow || w.dock) continue;\n\
               var g = w.frameGeometry;\n\
               var ws = (w.desktops && w.desktops.length > 0 && w.desktops[0].name) ? String(w.desktops[0].name) : (w.desktop > 0 ? String(w.desktop) : null);\n\
               var mon = (w.output && w.output.name) ? String(w.output.name) : null;\n\
               out.push({{\n\
                 id: w.internalId ? String(w.internalId) : null,\n\
                 title: String(w.caption || \"\"),\n\
                 app_id: String(w.desktopFileName || w.resourceClass || \"\"),\n\
                 pid: w.pid || 0,\n\
                 active: w === active,\n\
                 x: g ? Math.round(g.x) : null,\n\
                 y: g ? Math.round(g.y) : null,\n\
                 width: g ? Math.round(g.width) : null,\n\
                 height: g ? Math.round(g.height) : null,\n\
                 workspace: ws,\n\
                 monitor: mon,\n\
                 fullscreen: Boolean(w.fullScreen),\n\
                 maximized: Boolean(w.maximized),\n\
                 minimized: Boolean(w.minimized)\n\
               }});\n\
             }}\n\
             callDBus({dest:?}, {REPLY_PATH:?}, {REPLY_IFACE:?}, \"Report\", JSON.stringify(out));\n\
             }})();\n"
        );

        let mut file = OpenOptions::new().write(true).create_new(true).mode(0o600).open(&script_path).ok()?;
        file.write_all(script.as_bytes()).ok()?;
        drop(file);
        let path_str = script_path.to_str()?;

        let (tx, rx) = mpsc::channel();
        if let Ok(mut guard) = self.tx.lock() {
            *guard = Some(tx);
        }

        let result = (|| {
            let reply = bus
                .call_method(Some(KWIN_DEST), SCRIPTING_PATH, Some(SCRIPTING_IFACE), "loadScript", &(path_str, &plugin))
                .ok()?;
            let script_id: i32 = reply.body().deserialize().ok()?;
            if script_id < 0 {
                return None;
            }
            // Plasma 6 serves scripts at /Scripting/Script{id}; Plasma 5 uses /{id}.
            let p6 = format!("/Scripting/Script{script_id}");
            let p5 = format!("/{script_id}");
            let ran = bus.call_method(Some(KWIN_DEST), p6.as_str(), Some(SCRIPT_IFACE), "run", &()).is_ok()
                || bus.call_method(Some(KWIN_DEST), p5.as_str(), Some(SCRIPT_IFACE), "run", &()).is_ok();
            if !ran {
                return None;
            }
            rx.recv_timeout(Duration::from_millis(500)).ok()
        })();

        let _ = bus.call_method(Some(KWIN_DEST), SCRIPTING_PATH, Some(SCRIPTING_IFACE), "unloadScript", &(&plugin,));
        let _ = std::fs::remove_file(&script_path);
        if let Ok(mut guard) = self.tx.lock() {
            guard.take();
        }
        result
    }
}

#[derive(Deserialize)]
struct KwinWindow {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    title: String,
    #[serde(default)]
    app_id: String,
    #[serde(default)]
    pid: i64,
    #[serde(default)]
    active: bool,
    #[serde(default)]
    x: Option<i32>,
    #[serde(default)]
    y: Option<i32>,
    #[serde(default)]
    width: Option<i32>,
    #[serde(default)]
    height: Option<i32>,
    #[serde(default)]
    workspace: Option<String>,
    #[serde(default)]
    monitor: Option<String>,
    #[serde(default)]
    fullscreen: bool,
    #[serde(default)]
    maximized: bool,
    #[serde(default)]
    minimized: bool,
}

fn parse_list(json: &str) -> Vec<Window> {
    serde_json::from_str::<Vec<KwinWindow>>(json)
        .unwrap_or_default()
        .into_iter()
        .map(|w| {
            let geometry = match (w.x, w.y, w.width, w.height) {
                (Some(x), Some(y), Some(width), Some(height)) if width >= 0 && height >= 0 => {
                    Some(Geometry { x, y, width: width as u32, height: height as u32 })
                }
                _ => None,
            };
            Window {
                id: w.id.filter(|s| !s.is_empty()),
                title: w.title,
                app_id: w.app_id,
                app_name: None,
                pid: (w.pid > 0).then_some(w.pid as u32),
                backend: Backend::Kde,
                active: w.active,
                geometry,
                workspace: w.workspace.filter(|s| !s.is_empty()),
                monitor: w.monitor.filter(|s| !s.is_empty()),
                fullscreen: w.fullscreen,
                maximized: w.maximized,
                minimized: w.minimized,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_windows_with_braces_in_title() {
        let json = r#"[{"title":"{foo} \"bar\"","app_id":"kitty","pid":123,"active":true},{"title":"b","app_id":"firefox","pid":0,"active":false}]"#;
        let wins = parse_list(json);
        assert_eq!(wins.len(), 2);
        assert_eq!(wins[0].title, "{foo} \"bar\"");
        assert_eq!(wins[0].app_id, "kitty");
        assert_eq!(wins[0].pid, Some(123));
        assert!(wins[0].active);
        assert_eq!(wins[1].pid, None);
        assert!(!wins[1].active);
    }

    #[test]
    fn fuzz_malformed_kwin_json_never_panics() {
        let mut state: u64 = 0x1234_5678_9abc_def0;
        let alphabet = b"{}[]\":,0123456789-truefalsenull\\ \"title\"\"app_id\"\"pid\"\"active\"";
        for _ in 0..250 {
            let len = (state % 96) as usize;
            let mut s = String::with_capacity(len);
            for _ in 0..len {
                state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
                s.push(alphabet[(state >> 32) as usize % alphabet.len()] as char);
            }
            let _ = parse_list(&s);
        }
    }
}
