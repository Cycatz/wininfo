//! GNOME keeps window information inside GNOME Shell, so it needs one of
//! two Shell extensions that offer it on the session bus as JSON:
//!
//! - "Focused Window D-Bus" (github.com/flexagoon/focused-window-dbus,
//!   MIT): read-only, returns only the focused window. Tried first.
//! - "Window Calls" (github.com/ickyicky/window-calls): lists all windows
//!   with a focus flag; it can also move and close windows.
//!
//! Without either, this backend finds nothing.

use serde::Deserialize;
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
        parse_list(&list).into_iter().find(|w| w.active)
    }

    pub fn list(&mut self) -> Option<Vec<Window>> {
        if let Some(list) = self.call(WINDOW_CALLS) {
            return Some(parse_list(&list));
        }
        // Only Focused Window D-Bus: the list is the active window.
        self.active().map(|w| vec![w])
    }
}

#[derive(Deserialize)]
struct GnomeWindow {
    #[serde(default)]
    id: Option<i64>,
    title: Option<String>,
    #[serde(default)]
    wm_class: Option<String>,
    #[serde(default)]
    pid: Option<i64>,
    #[serde(default)]
    focus: Option<bool>,
    #[serde(default)]
    workspace: Option<i64>,
}

impl GnomeWindow {
    fn into_window(self) -> Option<Window> {
        let title = self.title?;
        let wm_class = self.wm_class.filter(|s| !s.is_empty());
        Some(Window {
            id: self.id.map(|i| i.to_string()),
            title,
            app_id: wm_class.clone().unwrap_or_default(),
            wm_class,
            app_name: None,
            pid: self.pid.filter(|&p| p > 0).map(|p| p as u32),
            backend: Backend::Gnome,
            // Focused Window D-Bus omits `focus` and only returns the focused window.
            active: self.focus.unwrap_or(true),
            geometry: None,
            workspace: self.workspace.map(|w| w.to_string()),
            monitor: None,
            fullscreen: false,
            maximized: false,
            minimized: false,
        })
    }
}

fn parse_object(json: &str) -> Option<Window> {
    serde_json::from_str::<GnomeWindow>(json).ok()?.into_window()
}

fn parse_list(json: &str) -> Vec<Window> {
    serde_json::from_str::<Vec<GnomeWindow>>(json)
        .unwrap_or_default()
        .into_iter()
        .filter_map(GnomeWindow::into_window)
        .collect()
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
    fn window_calls_list_with_braces_and_key_names() {
        let list = r#"[{"title":"fn main() {} \"focus\":true \"pid\":999","wm_class":"A","pid":1,"focus":false},{"title":"b","wm_class":"B","pid":2,"focus":true}]"#;
        let wins = parse_list(list);
        assert_eq!(wins.len(), 2);
        assert_eq!(wins[0].title, "fn main() {} \"focus\":true \"pid\":999");
        assert_eq!(wins[0].pid, Some(1));
        assert!(!wins[0].active);
        assert!(wins[1].active && wins[1].title == "b");
    }

    #[test]
    fn fuzz_malformed_json_never_panics() {
        let corpus = [
            "",
            "{",
            "}",
            "[]",
            "[{}]",
            "null",
            r#"{"title":null,"wm_class":123,"pid":"bad","focus":"yes"}"#,
            r#"{"title":"a","pid":-5}"#,
            r#"{"title":"a","pid":99999999999999999999999}"#,
            r#"[{"title":"\"{}\":[]","wm_class":null,"pid":0,"focus":true},"#,
            r#"{"title":"\uD800\uZZZZ"}"#,
        ];
        for input in corpus {
            let _ = parse_object(input);
            let _ = parse_list(input);
        }
        // Deterministic mutation fuzzing across arbitrary ASCII/UTF-8 slices.
        let mut state: u64 = 0x5eed_cafe_1234_5678;
        let alphabet = b"{}[]\":,0123456789-truefalsenull\\ \n\t\"title\"\"focus\"\"pid\"";
        for _ in 0..250 {
            let len = (state % 96) as usize;
            let mut s = String::with_capacity(len);
            for _ in 0..len {
                state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
                s.push(alphabet[(state >> 32) as usize % alphabet.len()] as char);
            }
            let _ = parse_object(&s);
            let _ = parse_list(&s);
        }
    }
}
