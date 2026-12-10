//! Fallback KDE backend using KWin's D-Bus scripting API (`org.kde.KWin /Scripting`).
//!
//! Used only when the native Wayland `org_kde_plasma_window_management` protocol
//! is unavailable (for example, when the caller has no `.desktop` file granting
//! that interface). Works on both KDE Plasma 5 and Plasma 6 without writing any
//! `.desktop` file.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use zbus::blocking::Connection;

use crate::{Backend, Window};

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
        let plugin = format!("wininfo_{}_{}", std::process::id(), id);
        let script_path = std::env::temp_dir().join(format!("{plugin}.js"));

        let script = format!(
            "(function() {{\n\
             var active = workspace.activeWindow || workspace.activeClient;\n\
             var list = workspace.windowList ? workspace.windowList() : (workspace.clientList ? workspace.clientList() : []);\n\
             var out = [];\n\
             for (var i = 0; i < list.length; i++) {{\n\
               var w = list[i];\n\
               if (!w || w.desktopWindow || w.dock) continue;\n\
               out.push({{\n\
                 title: String(w.caption || \"\"),\n\
                 app_id: String(w.desktopFileName || w.resourceClass || \"\"),\n\
                 pid: w.pid || 0,\n\
                 active: w === active\n\
               }});\n\
             }}\n\
             callDBus({dest:?}, {REPLY_PATH:?}, {REPLY_IFACE:?}, \"Report\", JSON.stringify(out));\n\
             }})();\n"
        );

        std::fs::write(&script_path, script).ok()?;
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

fn parse_list(json: &str) -> Vec<Window> {
    objects(json).into_iter().filter_map(parse_object).collect()
}

/// Splits a JSON array of flat `{...}` objects while ignoring braces inside strings.
fn objects(list: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let bytes = list.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'{' {
            let start = i;
            let mut in_str = false;
            let mut escape = false;
            i += 1;
            while i < bytes.len() {
                let b = bytes[i];
                if in_str {
                    if escape {
                        escape = false;
                    } else if b == b'\\' {
                        escape = true;
                    } else if b == b'"' {
                        in_str = false;
                    }
                } else if b == b'"' {
                    in_str = true;
                } else if b == b'}' {
                    out.push(&list[start..=i]);
                    break;
                }
                i += 1;
            }
        }
        i += 1;
    }
    out
}

fn parse_object(json: &str) -> Option<Window> {
    Some(Window {
        title: json_string(json, "title").unwrap_or_default(),
        app_id: json_string(json, "app_id").unwrap_or_default(),
        pid: json_number(json, "pid").filter(|&p| p > 0).map(|p| p as u32),
        backend: Backend::Kde,
        active: value_start(json, "active").is_some_and(|v| v.starts_with("true")),
    })
}

fn value_start<'a>(json: &'a str, key: &str) -> Option<&'a str> {
    let quoted = format!("\"{key}\"");
    let at = json.find(&quoted)? + quoted.len();
    Some(json[at..].trim_start_matches([' ', ':']))
}

fn json_number(json: &str, key: &str) -> Option<i64> {
    let v = value_start(json, key)?;
    let end = v.find(|c: char| !(c == '-' || c.is_ascii_digit())).unwrap_or(v.len());
    v[..end].parse().ok()
}

fn json_string(json: &str, key: &str) -> Option<String> {
    let v = value_start(json, key)?.strip_prefix('"')?;
    let mut out = String::new();
    let mut chars = v.chars();
    let mut pending_high: Option<u32> = None;
    while let Some(c) = chars.next() {
        match c {
            '"' => return Some(out),
            '\\' => match chars.next()? {
                'n' => out.push('\n'),
                't' => out.push('\t'),
                'r' => out.push('\r'),
                'b' => out.push('\u{8}'),
                'f' => out.push('\u{c}'),
                'u' => {
                    let hex: String = chars.by_ref().take(4).collect();
                    let unit = u32::from_str_radix(&hex, 16).ok()?;
                    if (0xD800..0xDC00).contains(&unit) {
                        pending_high = Some(unit);
                        continue;
                    }
                    let code = match pending_high.take() {
                        Some(high) if (0xDC00..0xE000).contains(&unit) => {
                            0x10000 + ((high - 0xD800) << 10) + (unit - 0xDC00)
                        }
                        _ => unit,
                    };
                    out.push(char::from_u32(code).unwrap_or('\u{FFFD}'));
                }
                other => out.push(other),
            },
            c => out.push(c),
        }
    }
    None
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
}
