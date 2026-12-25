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
//!
//! The live script starts on the first `wait` or the second call, so a single
//! call (one `wininfo active`) runs a one-shot script instead. It unloads
//! itself when its reports go unanswered (our process died, even by Ctrl+C),
//! and while it cannot be loaded, each call runs a one-shot script.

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
/// Reports in a row without an answer before the live script unloads itself.
const UNANSWERED: u32 = 20;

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
    /// The live script failed to load: try again after this.
    retry_at: Option<Instant>,
    /// The report count that `active` or `list` last read.
    read: u64,
    /// Calls to `list` (and so `active`) so far.
    calls: u32,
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
        self.calls = self.calls.saturating_add(1);
        // A single call does not need the live script; a second one likely
        // means more will follow.
        let want_live = self.live.is_some() || self.calls >= 2;
        let payload = match (want_live && self.ensure_live()).then(|| self.latest()).flatten() {
            Some(payload) => payload,
            None => self.query()?,
        };
        let wins = parse_list(&payload);
        (!wins.is_empty()).then_some(wins)
    }

    /// Blocks until the live script reports a change that `active` or `list`
    /// has not read yet, or `timeout` passes. Returns true on a change. It
    /// checks on the script at least every RECHECK, so a KWin restart during
    /// a long wait loads it again (and its first report ends the wait).
    pub fn wait(&mut self, timeout: Duration) -> bool {
        let end = Instant::now() + timeout;
        loop {
            let now = Instant::now();
            if now >= end {
                return false;
            }
            let step = (end - now).min(RECHECK);
            if self.ensure_live() {
                if self.shared.wait_past(self.read, step) {
                    return true;
                }
            } else {
                std::thread::sleep(step);
            }
        }
    }

    fn latest(&mut self) -> Option<String> {
        let state = self.shared.state.lock().ok()?;
        self.read = state.0;
        state.1.clone()
    }

    /// Makes sure the live script is loaded. Returns false if it cannot be.
    fn ensure_live(&mut self) -> bool {
        if self.retry_at.is_some_and(|t| Instant::now() < t) {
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
        match run_script(&bus, true) {
            Some(plugin) if self.shared.wait_past(before, FIRST_REPORT) => {
                self.live = Some(plugin);
                self.checked = Some(Instant::now());
                self.retry_at = None;
                true
            }
            failed => {
                if let Some(plugin) = failed {
                    unload(&bus, &plugin);
                }
                // KWin may be restarting: try again later.
                self.retry_at = Some(Instant::now() + RECHECK);
                false
            }
        }
    }

    /// Runs a one-shot script and returns its report.
    fn query(&mut self) -> Option<String> {
        let bus = self.bus()?;
        let before = self.shared.count();
        let plugin = run_script(&bus, false)?;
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

/// Writes the live or one-shot script to a private file, loads it into
/// KWin, and runs it. Returns the plugin name. A failed one is unloaded.
fn run_script(bus: &Connection, live: bool) -> Option<String> {
    let id = SEQ.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let kind = if live { "live" } else { "once" };
    let plugin = format!("wininfo_{kind}_{}_{}_{}", std::process::id(), id, nanos);
    let dir = std::env::var_os("XDG_RUNTIME_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    let path = dir.join(format!("{plugin}.js"));
    let dest = bus.unique_name().map(|n| n.as_str().to_owned()).unwrap_or_default();
    let script = if live { live_script(&dest, &plugin) } else { once_script(&dest) };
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

/// The script functions both kinds share: `send(gone, done)` reports every
/// window except `gone` (a window being removed) to our D-Bus object, and
/// calls `done` when our process answers.
fn script_defs(dest: &str) -> String {
    format!(
        r#"var ws = workspace;
function activeWindow() {{ return ws.activeWindow || ws.activeClient; }}
function windows() {{ return ws.windowList ? ws.windowList() : (ws.clientList ? ws.clientList() : []); }}
function send(gone, done) {{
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
      wm_class: String(w.resourceClass || ""),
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
  var json = JSON.stringify(out);
  if (done) callDBus({dest:?}, {REPLY_PATH:?}, {REPLY_IFACE:?}, "Report", json, done);
  else callDBus({dest:?}, {REPLY_PATH:?}, {REPLY_IFACE:?}, "Report", json);
}}
"#
    )
}

fn once_script(dest: &str) -> String {
    format!("(function() {{\n{}send(null);\n}})();\n", script_defs(dest))
}

/// Reports now, then on each change. Plasma 6 names come first, then the
/// Plasma 5 ones.
///
/// After UNANSWERED reports in a row get no answer (our process is gone),
/// the script asks KWin to unload it. A slow answer only costs a reload:
/// `ensure_live` notices within RECHECK.
///
/// While a window is moved or resized by hand, its geometry changes are not
/// reported; one report follows when the move or resize ends.
fn live_script(dest: &str, plugin: &str) -> String {
    format!(
        r#"(function() {{
{defs}var unanswered = 0;
function report(gone) {{
  if (unanswered >= {UNANSWERED}) {{
    callDBus({KWIN_DEST:?}, {SCRIPTING_PATH:?}, {SCRIPTING_IFACE:?}, "unloadScript", {plugin:?});
    return;
  }}
  unanswered++;
  send(gone, function() {{ unanswered = 0; }});
}}
function moving(w) {{ return Boolean(w.move || w.resize); }}
function track(w) {{
  if (!w) return;
  var signals = [w.captionChanged, w.desktopsChanged || w.desktopChanged, w.outputChanged || w.screenChanged,
                 w.fullScreenChanged, w.minimizedChanged, w.maximizedChanged];
  for (var i = 0; i < signals.length; i++) if (signals[i]) signals[i].connect(function() {{ report(null); }});
  // Only the active window's geometry, and not during a drag.
  if (w.frameGeometryChanged) w.frameGeometryChanged.connect(function() {{
    if (w === activeWindow() && !moving(w)) report(null);
  }});
  if (w.interactiveMoveResizeFinished) w.interactiveMoveResizeFinished.connect(function() {{ report(null); }});
}}
var list = windows();
for (var i = 0; i < list.length; i++) track(list[i]);
var added = ws.windowAdded || ws.clientAdded;
if (added) added.connect(function(w) {{ track(w); report(null); }});
var removed = ws.windowRemoved || ws.clientRemoved;
if (removed) removed.connect(function(w) {{ report(w); }});
var activated = ws.windowActivated || ws.clientActivated;
if (activated) activated.connect(function() {{ report(null); }});
if (ws.clientFinishUserMovedResized) ws.clientFinishUserMovedResized.connect(function() {{ report(null); }});
report(null);
}})();
"#,
        defs = script_defs(dest)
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
    wm_class: String,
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
                wm_class: (!w.wm_class.is_empty()).then_some(w.wm_class),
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
        let json = r#"[{"title":"{foo} \"bar\"","app_id":"org.mozilla.firefox","wm_class":"firefox","pid":123,"active":true},{"title":"b","app_id":"firefox","pid":0,"active":false}]"#;
        let wins = parse_list(json);
        assert_eq!(wins.len(), 2);
        assert_eq!(wins[0].title, "{foo} \"bar\"");
        assert_eq!(wins[0].app_id, "org.mozilla.firefox");
        assert_eq!(wins[0].wm_class.as_deref(), Some("firefox"));
        assert_eq!(wins[0].pid, Some(123));
        assert!(wins[0].active);
        assert_eq!(wins[1].wm_class, None);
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

    #[test]
    fn report_wakes_a_waiting_thread() {
        let shared = Arc::new(Shared::default());
        let reply = Reply { shared: Arc::clone(&shared) };
        let sender = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            reply.report("[]".into());
        });
        let start = Instant::now();
        assert!(shared.wait_past(0, Duration::from_secs(5)), "the report should end the wait");
        assert!(start.elapsed() < Duration::from_secs(2), "woke late: {:?}", start.elapsed());
        sender.join().unwrap();
        // Already past: no wait. Nothing new: a timeout.
        assert!(shared.wait_past(0, Duration::ZERO));
        assert!(!shared.wait_past(1, Duration::from_millis(50)));
        assert_eq!(shared.count(), 1);
    }

    /// Runs the generated scripts in Node against a fake KWin; see
    /// kwin_test_harness.js. Skipped where Node is missing.
    #[test]
    fn scripts_behave_in_a_fake_kwin() {
        if std::process::Command::new("node").arg("--version").output().is_err() {
            eprintln!("skip: node not found");
            return;
        }
        let plugin = "wininfo_live_test";
        let prelude = format!(
            "const SCRIPT_LIVE = {}; const SCRIPT_ONCE = {}; const PLUGIN = {}; const UNANSWERED = {};\n",
            serde_json::to_string(&live_script(":1.42", plugin)).unwrap(),
            serde_json::to_string(&once_script(":1.42")).unwrap(),
            serde_json::to_string(plugin).unwrap(),
            UNANSWERED,
        );
        let file = std::env::temp_dir().join(format!("wininfo-kwin-test-{}.js", std::process::id()));
        std::fs::write(&file, prelude + include_str!("kwin_test_harness.js")).unwrap();
        let out = std::process::Command::new("node").arg(&file).output().unwrap();
        let _ = std::fs::remove_file(&file);
        assert!(
            out.status.success(),
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }
}
