//! GNOME keeps window information inside GNOME Shell, so it needs one of
//! two Shell extensions that offer it on the session bus as JSON:
//!
//! - "Focused Window D-Bus" (github.com/flexagoon/focused-window-dbus,
//!   MIT): read-only, returns only the focused window. Tried first.
//! - "Window Calls" (github.com/ickyicky/window-calls): lists all windows
//!   with a focus flag; it can also move and close windows.
//!
//! Without either, this backend finds nothing.

use zbus::blocking::Connection;

use crate::{Backend, Window};

const FOCUSED: (&str, &str, &str) = (
    "/org/gnome/shell/extensions/FocusedWindow",
    "org.gnome.shell.extensions.FocusedWindow",
    "Get",
);
const WINDOW_CALLS: (&str, &str, &str) =
    ("/org/gnome/Shell/Extensions/Windows", "org.gnome.Shell.Extensions.Windows", "List");

#[derive(Default)]
pub(crate) struct Gnome {
    bus: Option<Connection>,
    tried: bool,
}

impl Gnome {
    fn bus(&mut self) -> Option<&Connection> {
        if self.bus.is_none() && !self.tried {
            self.tried = true;
            self.bus = Connection::session().ok();
        }
        self.bus.as_ref()
    }

    /// Calls a method that returns one JSON string.
    fn call(&mut self, (path, interface, method): (&str, &str, &str)) -> Option<String> {
        let bus = self.bus()?;
        let reply = bus.call_method(Some("org.gnome.Shell"), path, Some(interface), method, &()).ok()?;
        reply.body().deserialize::<String>().ok()
    }

    pub fn active(&mut self) -> Option<Window> {
        if let Some(json) = self.call(FOCUSED) {
            let mut win = parse_object(&json)?;
            win.active = true;
            return Some(win);
        }
        let list = self.call(WINDOW_CALLS)?;
        objects(&list).into_iter().filter_map(parse_object).find(|w| w.active)
    }

    pub fn list(&mut self) -> Option<Vec<Window>> {
        if let Some(list) = self.call(WINDOW_CALLS) {
            return Some(objects(&list).into_iter().filter_map(parse_object).collect());
        }
        // Only Focused Window D-Bus: the list is the active window.
        self.active().map(|w| vec![w])
    }
}

/// The flat `{...}` objects in Window Calls' JSON array. Their fields are
/// plain values, so objects never nest.
fn objects(list: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = list;
    while let Some(start) = rest.find('{') {
        let Some(len) = rest[start..].find('}') else { break };
        out.push(&rest[start..=start + len]);
        rest = &rest[start + len + 1..];
    }
    out
}

fn parse_object(json: &str) -> Option<Window> {
    let title = json_string(json, "title")?;
    Some(Window {
        title,
        app_id: json_string(json, "wm_class").unwrap_or_default(),
        pid: json_number(json, "pid").filter(|&p| p > 0).map(|p| p as u32),
        backend: Backend::Gnome,
        // Focused Window D-Bus only ever returns the focused window.
        active: value_start(json, "focus").is_none_or(|v| v.starts_with("true")),
    })
}

/// Where the value of "key" starts in a flat JSON object.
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
                other => out.push(other), // \" \\ \/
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
    fn focused_window_dbus() {
        let w = parse_object(r#"{"title":"Calc \"x\" é 😀","wm_class":"org.gnome.Calculator","pid":56643,"id":1}"#)
            .unwrap();
        assert_eq!(w.title, "Calc \"x\" é 😀");
        assert_eq!(w.app_id, "org.gnome.Calculator");
        assert_eq!(w.pid, Some(56643));
        assert!(w.active);
    }

    #[test]
    fn window_calls_list() {
        let list = r#"[{"title":"a","wm_class":"A","pid":1,"focus":false},{"title":"b","wm_class":"B","pid":2,"focus":true}]"#;
        let wins: Vec<Window> = objects(list).into_iter().filter_map(parse_object).collect();
        assert_eq!(wins.len(), 2);
        assert!(!wins[0].active);
        assert!(wins[1].active && wins[1].title == "b");
    }
}
