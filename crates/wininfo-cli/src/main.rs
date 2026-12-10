//! wininfo: the active window, and the program in front. See USAGE.

use std::io::{self, Write};
use std::process::ExitCode;
use std::time::Duration;

use serde_json::{Value, json};
use wininfo::{Backend, Backends, Window, Wininfo};

const USAGE: &str = "\
usage: wininfo [command] [options]

commands:
  active        the active window (the default)
  list          every window, the active one marked
  watch         the active window now, then each time it changes
  proc PID      the program in front for a pid (in a terminal: the
                program running in it)

options:
  -f, --format FORMAT   print FORMAT instead of JSON, one line each.
                        Fields: {id} {title} {app_id} {app_name} {pid}
                        {backend} {active} {workspace} {monitor}
                        {program} {command} {exe} {cwd}
                        e.g. -f '{app_id}: {title}'
  -b, --backend LIST    use only these backends, e.g. kde or x11,gnome
                        (kde, wlr, gnome, x11, macos, windows)
  -n, --no-foreground   skip the program in front (faster)
  -i, --interval MS     watch: also check every MS milliseconds
                        (default 2000), for desktops without events
  -h, --help            this text
";

struct Options {
    format: Option<String>,
    foreground: bool,
}

fn window_json(win: &Window, fg: Option<&wininfo::Process>) -> Value {
    let geometry = win.geometry.map(|g| {
        json!({
            "x": g.x,
            "y": g.y,
            "width": g.width,
            "height": g.height,
        })
    });
    let mut v = json!({
        "id": win.id,
        "backend": win.backend.name(),
        "active": win.active,
        "title": win.title,
        "app_id": win.app_id,
        "app_name": win.app_name,
        "pid": win.pid,
        "geometry": geometry,
        "workspace": win.workspace,
        "monitor": win.monitor,
        "fullscreen": win.fullscreen,
        "maximized": win.maximized,
        "minimized": win.minimized,
    });
    if let Some(fg) = fg {
        v["foreground"] = process_json(fg);
    }
    v
}

fn process_json(p: &wininfo::Process) -> Value {
    json!({
        "pid": p.pid,
        "name": p.name,
        "command": p.command,
        "exe": p.exe.as_ref().map(|e| e.display().to_string()),
        "cwd": p.cwd.as_ref().map(|c| c.display().to_string()).unwrap_or_default(),
    })
}

fn render(format: &str, field: impl Fn(&str) -> Option<String>) -> String {
    let mut out = String::new();
    let mut rest = format;
    while let Some(c) = rest.chars().next() {
        if let Some(tail) = rest.strip_prefix("\\n") {
            out.push('\n');
            rest = tail;
        } else if let Some(tail) = rest.strip_prefix("\\t") {
            out.push('\t');
            rest = tail;
        } else if c == '{' && rest.contains('}') {
            let end = rest.find('}').unwrap();
            let key = &rest[1..end];
            match field(key) {
                Some(value) => out.push_str(&value),
                None => out.push_str(&rest[..=end]), // unknown: as written
            }
            rest = &rest[end + 1..];
        } else {
            out.push(c);
            rest = &rest[c.len_utf8()..];
        }
    }
    out
}

fn write_line(line: &str) -> bool {
    let mut out = io::stdout().lock();
    match writeln!(out, "{line}") {
        Ok(()) => true,
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => false,
        Err(e) => {
            eprintln!("wininfo: write error: {e}");
            false
        }
    }
}

fn print_window(win: &Window, opt: &Options) -> bool {
    let fg = if opt.foreground { win.pid.and_then(wininfo::foreground) } else { None };
    let line = match &opt.format {
        None => window_json(win, fg.as_ref()).to_string(),
        Some(format) => render(format, |key| {
            Some(match key {
                "id" => win.id.clone().unwrap_or_default(),
                "title" => win.title.clone(),
                "app_id" => win.app_id.clone(),
                "app_name" => win.app_name.clone().unwrap_or_default(),
                "pid" => win.pid.unwrap_or(0).to_string(),
                "backend" => win.backend.name().to_string(),
                "active" => (win.active as u8).to_string(),
                "workspace" => win.workspace.clone().unwrap_or_default(),
                "monitor" => win.monitor.clone().unwrap_or_default(),
                "program" => fg.as_ref().map(|p| p.name.clone()).unwrap_or_default(),
                "command" => fg.as_ref().map(|p| p.command.join(" ")).unwrap_or_default(),
                "exe" => fg
                    .as_ref()
                    .and_then(|p| p.exe.as_ref())
                    .map(|e| e.display().to_string())
                    .unwrap_or_default(),
                "cwd" => fg
                    .as_ref()
                    .and_then(|p| p.cwd.as_ref())
                    .map(|c| c.display().to_string())
                    .unwrap_or_default(),
                _ => return None,
            })
        }),
    };
    write_line(&line)
}

fn not_found(wi: &Wininfo, what: &str) -> ExitCode {
    let seen: Vec<&str> = wi.backends_seen().iter().map(|b| b.name()).collect();
    eprintln!(
        "wininfo: no backend knows {what} (backends that answered: {}).\n\
         On KDE, wininfo needs a .desktop file with \
         X-KDE-Wayland-Interfaces=org_kde_plasma_window_management; on GNOME, \
         the Focused Window D-Bus or Window Calls extension. On macOS, titles \
         need the Screen Recording permission.",
        if seen.is_empty() { "none".to_string() } else { seen.join(",") }
    );
    ExitCode::from(1)
}

fn usage_error() -> ExitCode {
    eprint!("{USAGE}");
    ExitCode::from(2)
}

fn main() -> ExitCode {
    let mut opt = Options { format: None, foreground: true };
    let mut command: Option<String> = None;
    let mut pid_arg: Option<String> = None;
    let mut backends = Backends::ALL;
    let mut interval = Duration::from_millis(2000);

    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "-h" | "--help" => {
                print!("{USAGE}");
                return ExitCode::SUCCESS;
            }
            "-f" | "--format" => match args.next() {
                Some(f) => opt.format = Some(f),
                None => return usage_error(),
            },
            "-b" | "--backend" => {
                let Some(list) = args.next() else { return usage_error() };
                let mut set = Backends::none();
                for name in list.split(',') {
                    match Backend::from_name(name) {
                        Some(b) => set = set.with(b),
                        None => {
                            eprintln!("wininfo: unknown backend '{name}'");
                            return ExitCode::from(2);
                        }
                    }
                }
                backends = set;
            }
            "-i" | "--interval" => match args.next().and_then(|v| v.parse().ok()) {
                Some(ms) if ms > 0 => interval = Duration::from_millis(ms),
                _ => return usage_error(),
            },
            "-n" | "--no-foreground" => opt.foreground = false,
            "--watch" => command = Some("watch".into()), // older spelling
            _ if !a.starts_with('-') && command.is_none() => command = Some(a),
            _ if !a.starts_with('-') && command.as_deref() == Some("proc") && pid_arg.is_none() => {
                pid_arg = Some(a)
            }
            _ => return usage_error(),
        }
    }

    match command.as_deref().unwrap_or("active") {
        "proc" => {
            let Some(pid) = pid_arg.and_then(|p| p.parse::<u32>().ok()).filter(|&p| p > 0) else {
                eprintln!("usage: wininfo proc PID");
                return ExitCode::from(2);
            };
            let Some(fg) = wininfo::foreground(pid) else {
                eprintln!("wininfo: cannot read pid {pid}");
                return ExitCode::from(1);
            };
            let line = match &opt.format {
                None => process_json(&fg).to_string(),
                Some(format) => render(format, |key| {
                    Some(match key {
                        "pid" => fg.pid.to_string(),
                        "program" => fg.name.clone(),
                        "command" => fg.command.join(" "),
                        "exe" => fg.exe.as_ref().map(|e| e.display().to_string()).unwrap_or_default(),
                        "cwd" => fg.cwd.as_ref().map(|c| c.display().to_string()).unwrap_or_default(),
                        "id" | "title" | "app_id" | "app_name" | "backend" | "active" | "workspace" | "monitor" => {
                            String::new()
                        }
                        _ => return None,
                    })
                }),
            };
            write_line(&line);
            ExitCode::SUCCESS
        }
        "active" => {
            let mut wi = Wininfo::with_backends(backends);
            match wi.active() {
                Some(win) => {
                    print_window(&win, &opt);
                    ExitCode::SUCCESS
                }
                None => not_found(&wi, "the active window"),
            }
        }
        "list" => {
            let mut wi = Wininfo::with_backends(backends);
            match wi.list().filter(|l| !l.is_empty()) {
                Some(list) => {
                    for win in &list {
                        if !print_window(win, &opt) {
                            break;
                        }
                    }
                    ExitCode::SUCCESS
                }
                None => not_found(&wi, "any window"),
            }
        }
        "watch" => {
            let mut wi = Wininfo::with_backends(backends);
            wi.watch(interval, |win| print_window(win, &opt));
            ExitCode::SUCCESS
        }
        _ => usage_error(),
    }
}
