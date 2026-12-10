//! Processes on Windows, through sysinfo (it reads the command line and
//! folder from each process's memory, which Windows offers no plain call
//! for).
//!
//! Windows has no controlling terminals, so the program in front is found
//! another way: the newest process under the window's process that has no
//! children of its own, leaving out console hosts. In Windows Terminal
//! with nvim open, that is nvim.

use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

use crate::Process;

/// Helpers every console app has; never the program in front.
const HOSTS: [&str; 3] = ["conhost.exe", "OpenConsole.exe", "wslhost.exe"];

/// Terminal emulators and shells whose foreground child should be resolved.
/// Non-terminal apps (browsers, editors) return themselves instead of a helper.
const TERMINALS: [&str; 17] = [
    "WindowsTerminal.exe",
    "wt.exe",
    "wezterm-gui.exe",
    "alacritty.exe",
    "kitty.exe",
    "mintty.exe",
    "cmd.exe",
    "powershell.exe",
    "pwsh.exe",
    "ConEmu.exe",
    "ConEmu64.exe",
    "Hyper.exe",
    "Tabby.exe",
    "rio.exe",
    "ghostty.exe",
    "conhost.exe",
    "OpenConsole.exe",
];

fn is_terminal(name: &std::ffi::OsStr) -> bool {
    TERMINALS.iter().any(|t| name.eq_ignore_ascii_case(t))
}

fn system(kind: ProcessRefreshKind) -> Option<System> {
    let mut sys = System::new().ok()?;
    sys.refresh_processes_specifics(ProcessesToUpdate::All, true, kind);
    Some(sys)
}

pub fn newest_leaf(pid: u32) -> Option<u32> {
    let sys = system(ProcessRefreshKind::nothing())?;
    let procs = sys.processes();
    let root = procs.get(&Pid::from_u32(pid))?;
    if !is_terminal(root.name()) {
        return None;
    }
    let parent_of = |p: &Pid| procs.get(p).and_then(|p| p.parent());
    let descends = |mut p: Pid| {
        for _ in 0..64 {
            match parent_of(&p) {
                Some(up) if up.as_u32() == pid => return true,
                Some(up) if up != p => p = up,
                _ => return false,
            }
        }
        false
    };
    // Not the caller itself, when it runs under the window (a test, or
    // wininfo started from that terminal).
    let me = Pid::from_u32(std::process::id());
    let has_children: std::collections::HashSet<Pid> = procs.values().filter_map(|p| p.parent()).collect();
    procs
        .iter()
        .filter(|(p, proc_)| {
            **p != me
                && !has_children.contains(p)
                && !HOSTS.iter().any(|h| proc_.name().eq_ignore_ascii_case(h))
                && descends(**p)
        })
        .max_by_key(|(_, p)| p.start_time())
        .map(|(p, _)| p.as_u32())
}

pub fn process(pid: u32) -> Option<Process> {
    let mut sys = System::new().ok()?;
    let kind = ProcessRefreshKind::nothing()
        .with_cmd(UpdateKind::Always)
        .with_exe(UpdateKind::Always)
        .with_cwd(UpdateKind::Always);
    sys.refresh_processes_specifics(ProcessesToUpdate::Some(&[Pid::from_u32(pid)]), true, kind);
    let p = sys.process(Pid::from_u32(pid))?;
    let name = p.name().to_string_lossy();
    Some(Process {
        pid,
        name: name.strip_suffix(".exe").unwrap_or(&name).to_string(),
        command: p.cmd().iter().map(|a| a.to_string_lossy().into_owned()).collect(),
        exe: p.exe().map(|e| e.to_path_buf()),
        cwd: p.cwd().map(|c| c.to_path_buf()),
    })
}
