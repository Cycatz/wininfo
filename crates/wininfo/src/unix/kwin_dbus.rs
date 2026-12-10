//! Fallback KDE backend using KWin's D-Bus scripting API (`org.kde.KWin /Scripting`).
//!
//! Used only when the native Wayland `org_kde_plasma_window_management` protocol
//! is unavailable (for example, when the caller has no `.desktop` file granting
//! that interface). Works on both KDE Plasma 5 and Plasma 6 without writing any
//! `.desktop` file.
//!
//! It loads one KWin script that stays loaded and calls back on our own D-Bus
//! object with the window list each time the focus, a title, a window state,
//! or the active window's geometry changes. `active` and `list` read the
//! latest report, and `wait` wakes on the next one, so `watch` reacts at once.
//! If that script cannot be loaded, each call runs a one-shot script instead.

use std::fs::OpenOptions;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::Deserialize;
use zbus::blocking::Connection;

use crate::{Backend, Geometry, Window};

const KWIN_DEST: &str = "org.kde.KWin";
const SCRIPTING_PATH: &str = "/Scripting";
const SCRIPTING_IFACE: &str = "org.kde.kwin.Scripting";
const SCRIPT_IFACE: &str = "org.kde.kwin.Script";
const REPLY_PATH: &str = "/wininfo";
const REPLY_IFACE: &str = "io.github.cycatz.wininfo.Reply";

/// How long to wait for a script's first report.
const FIRST_REPORT: Duration = Duration::from_millis(500);
/// How often to ask KWin whether the live script is still loaded. A KWin
/// restart drops it, and it is then loaded again.
const RECHECK: Duration = Duration::from_secs(5);

static SEQ: AtomicU64 = AtomicU64::new(0);

/// The latest report from a script, and how many reports came so far.
#[derive(Default)]
struct Shared {
    state: Mutex<(u64, Option<String>)>,
    changed: Condvar,
}

impl Shared {
    fn count(&self) -> u64 {
        self.state.lock().map_or(0, |s| s.0)
    }

    /// Waits until more than `seen` reports came, or `timeout` passes.
    /// Returns true if a new report came.
    fn wait_past(&self, seen: u64, timeout: Duration) -> bool {
        let Ok(guard) = self.state.lock() else { return false };
        self.changed.wait_timeout_while(guard, timeout, |s| s.0 <= seen).is_ok_and(|(s, _)| s.0 > seen)
    }
}

struct Reply {
    shared: Arc<Shared>,
}

#[zbus::interface(name = "io.github.cycatz.wininfo.Reply")]
impl Reply {
    fn report(&self, payload: String) {
        if let Ok(mut state) = self.shared.state.lock() {
            state.0 += 1;
            state.1 = Some(payload);
            self.shared.changed.notify_all();
        }
    }
}

#[derive(Default)]
pub(crate) struct KwinDbus {
    bus: Option<Connection>,
    shared: Arc<Shared>,
    tried: bool,
    /// The live script's name, while KWin has it loaded.
    live: Option<String>,
    /// When KWin last said the live script is loaded.
    checked: Option<Instant>,
    /// The live script failed to load: use one-shot scripts from now on.
    no_live: bool,
    /// The report count that `active` or `list` last read.
    read: u64,
}

impl KwinDbus {
    fn bus(&mut self) -> Option<Connection> {
        if self.bus.is_none() && !self.tried {
            self.tried = true;
            if let Ok(conn) = Connection::session() {
                let reply = Reply { shared: Arc::clone(&self.shared) };
                if conn.object_server().at(REPLY_PATH, reply).is_ok() {
                    self.bus = Some(conn);
                }
            }
        }
        self.bus.clone()
    }

    pub fn active(&mut self) -> Option<Window> {
        self.list()?.into_iter().find(|w| w.active)
    }

    pub fn list(&mut self) -> Option<Vec<Window>> {
        let payload = match self.ensure_live().then(|| self.latest()).flatten() {
            Some(payload) => payload,
            None => self.query()?,
        };
        let wins = parse_list(&payload);
        (!wins.is_empty()).then_some(wins)
    }

    /// True while the live script reports changes, so `wait` can wake on them.
    pub fn is_live(&self) -> bool {
        self.live.is_some()
    }

    /// Blocks until the live script reports a change that `active` or `list`
    /// has not read yet, or `timeout` passes. Returns true on a change.
    pub fn wait(&mut self, timeout: Duration) -> bool {
        self.shared.wait_past(self.read, timeout)
    }

    fn latest(&mut self) -> Option<String> {
        let state = self.shared.state.lock().ok()?;
        self.read = state.0;
        state.1.clone()
    }

    /// Makes sure the live script is loaded. Returns false if it cannot be.
    fn ensure_live(&mut self) -> bool {
        if self.no_live {
            return false;
        }
        let Some(bus) = self.bus() else { return false };
        if let Some(plugin) = &self.live {
            if self.checked.is_some_and(|t| t.elapsed() < RECHECK) {
                return true;
            }
            let loaded = bus
                .call_method(Some(KWIN_DEST), SCRIPTING_PATH, Some(SCRIPTING_IFACE), "isScriptLoaded", &(plugin,))
                .ok()
                .and_then(|r| r.body().deserialize::<bool>().ok())
                .unwrap_or(false);
            if loaded {
                self.checked = Some(Instant::now());
                return true;
            }
            self.live = None;
        }
        let before = self.shared.count();
        match run_script(&bus, &live_script(&bus), true) {
            Some(plugin) if self.shared.wait_past(before, FIRST_REPORT) => {
                self.live = Some(plugin);
                self.checked = Some(Instant::now());
                true
            }
            Some(plugin) => {
                unload(&bus, &plugin);
                self.no_live = true;
                false
            }
            None => {
                self.no_live = true;
                false
            }
        }
    }

    /// Runs a one-shot script and returns its report.
    fn query(&mut self) -> Option<String> {
        let bus = self.bus()?;
        let before = self.shared.count();
        let plugin = run_script(&bus, &once_script(&bus), false)?;
        let got = self.shared.wait_past(before, FIRST_REPORT);
        unload(&bus, &plugin);
        got.then(|| self.latest()).flatten()
    }
}

impl Drop for KwinDbus {
    fn drop(&mut self) {
        if let (Some(bus), Some(plugin)) = (&self.bus, &self.live) {
            unload(bus, plugin);
        }
    }
}

/// Writes `script` to a private file, loads it into KWin, and runs it.
/// Returns the plugin name. A failed one is unloaded again.
fn run_script(bus: &Connection, script: &str, live: bool) -> Option<String> {
    let id = SEQ.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let kind = if live { "live" } else { "once" };
    let plugin = format!("wininfo_{kind}_{}_{}_{}", std::process::id(), id, nanos);
    let dir = std::env::var_os("XDG_RUNTIME_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    let path = dir.join(format!("{plugin}.js"));
    let mut file = OpenOptions::new().write(true).create_new(true).mode(0o600).open(&path).ok()?;
    let wrote = file.write_all(script.as_bytes()).is_ok();
    drop(file);

    let ran = wrote
        && path.to_str().is_some_and(|path_str| {
            let Some(script_id) = bus
                .call_method(Some(KWIN_DEST), SCRIPTING_PATH, Some(SCRIPTING_IFACE), "loadScript", &(path_str, &plugin))
                .ok()
                .and_then(|r| r.body().deserialize::<i32>().ok())
                .filter(|&id| id >= 0)
            else {
                return false;
            };
            // Plasma 6 serves scripts at /Scripting/Script{id}; Plasma 5 uses /{id}.
            let p6 = format!("/Scripting/Script{script_id}");
            let p5 = format!("/{script_id}");
            bus.call_method(Some(KWIN_DEST), p6.as_str(), Some(SCRIPT_IFACE), "run", &()).is_ok()
                || bus.call_method(Some(KWIN_DEST), p5.as_str(), Some(SCRIPT_IFACE), "run", &()).is_ok()
        });
    let _ = std::fs::remove_file(&path);
    if ran {
        Some(plugin)
    } else {
        unload(bus, &plugin);
        None
    }
}

fn unload(bus: &Connection, plugin: &str) {
    let _ = bus.call_method(Some(KWIN_DEST), SCRIPTING_PATH, Some(SCRIPTING_IFACE), "unloadScript", &(plugin,));
}

/// The script functions both kinds share: `send(gone)` reports every window
/// except `gone` (a window being removed) to our D-Bus object.
fn script_defs(bus: &Connection) -> String {
    let dest = bus.unique_name().map(|n| n.as_str().to_owned()).unwrap_or_default();
    format!(
        r#"var ws = workspace;
function activeWindow() {{ return ws.activeWindow || ws.activeClient; }}
function windows() {{ return ws.windowList ? ws.windowList() : (ws.clientList ? ws.clientList() : []); }}
function send(gone) {{
  var active = activeWindow();
  var list = windows();
  var out = [];
  for (var i = 0; i < list.length; i++) {{
    var w = list[i];
    if (!w || w === gone || w.desktopWindow || w.dock) continue;
    var g = w.frameGeometry;
    var desk = (w.desktops && w.desktops.length > 0 && w.desktops[0].name) ? String(w.desktops[0].name) : (w.desktop > 0 ? String(w.desktop) : null);
    var mon = (w.output && w.output.name) ? String(w.output.name) : null;
    out.push({{
      id: w.internalId ? String(w.internalId) : null,
      title: String(w.caption || ""),
      app_id: String(w.desktopFileName || w.resourceClass || ""),
      pid: w.pid || 0,
      active: w === active,
      x: g ? Math.round(g.x) : null,
      y: g ? Math.round(g.y) : null,
      width: g ? Math.round(g.width) : null,
      height: g ? Math.round(g.height) : null,
      workspace: desk,
      monitor: mon,
      fullscreen: Boolean(w.fullScreen),
      maximized: Boolean(w.maximized),
      minimized: Boolean(w.minimized)
    }});
  }}
  callDBus({dest:?}, {REPLY_PATH:?}, {REPLY_IFACE:?}, "Report", JSON.stringify(out));
}}
"#
    )
}

fn once_script(bus: &Connection) -> String {
    format!("(function() {{\n{}send(null);\n}})();\n", script_defs(bus))
}

/// Reports now, then on each change. Plasma 6 names come first, then the
/// Plasma 5 ones.
fn live_script(bus: &Connection) -> String {
    format!(
        r#"(function() {{
{defs}function track(w) {{
  if (!w) return;
  var signals = [w.captionChanged, w.desktopsChanged || w.desktopChanged, w.outputChanged || w.screenChanged,
                 w.fullScreenChanged, w.minimizedChanged, w.maximizedChanged];
  for (var i = 0; i < signals.length; i++) if (signals[i]) signals[i].connect(function() {{ send(null); }});
  // Only the active window's moves, so dragging other windows sends nothing.
  if (w.frameGeometryChanged) w.frameGeometryChanged.connect(function() {{ if (w === activeWindow()) send(null); }});
}}
var list = windows();
for (var i = 0; i < list.length; i++) track(list[i]);
var added = ws.windowAdded || ws.clientAdded;
if (added) added.connect(function(w) {{ track(w); send(null); }});
var removed = ws.windowRemoved || ws.clientRemoved;
if (removed) removed.connect(function(w) {{ send(w); }});
var activated = ws.windowActivated || ws.clientActivated;
if (activated) activated.connect(function() {{ send(null); }});
send(null);
}})();
"#,
        defs = script_defs(bus)
    )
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
