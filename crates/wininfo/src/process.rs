//! Process facts for any pid: name, command line, folder, and the program
//! in front of a terminal.
//!
//! Each system only says how to read its process table ([`Stat`] for every
//! process, and the facts for one pid); finding the program in front is
//! shared.

#[cfg(not(windows))]
use std::collections::HashMap;

use crate::Process;

/// The facts for exactly this pid.
pub fn process(pid: u32) -> Option<Process> {
    imp::process(pid)
}

/// The process in front for a window's pid. For a terminal it is the
/// program running in the terminal's shell, such as nvim or claude: the
/// foreground process group of a terminal among the pid's children. A
/// terminal with several tabs has several; the one whose front program
/// started last wins, which is usually the tab in use, but not always.
/// For any other pid it is that process itself.
pub fn foreground(pid: u32) -> Option<Process> {
    #[cfg(windows)]
    {
        process(imp::newest_leaf(pid).unwrap_or(pid))
    }
    #[cfg(not(windows))]
    {
        let all = imp::all();
        let Some(me) = all.get(&pid) else {
            return process(pid);
        };
        process(front_of(&all, pid, me).unwrap_or(pid))
    }
}

/// One row of the process table. Not on Windows, which has no
/// controlling terminals.
#[cfg(not(windows))]
#[derive(Clone, Copy, Debug)]
#[cfg_attr(not(has_platform), allow(dead_code))]
struct Stat {
    ppid: u32,
    pgrp: i32,
    /// The controlling terminal, 0 for none.
    tty: u64,
    /// The process group in front on that terminal.
    tpgid: i32,
    /// When it started, in any unit that grows with time.
    start: u64,
}

#[cfg(not(windows))]
fn descends_from(all: &HashMap<u32, Stat>, mut pid: u32, ancestor: u32) -> bool {
    for _ in 0..64 {
        let Some(s) = all.get(&pid) else { return false };
        if s.ppid == ancestor {
            return true;
        }
        if s.ppid <= 1 {
            return false;
        }
        pid = s.ppid;
    }
    false
}

#[cfg(not(windows))]
/// A terminal's children sit on a terminal of their own (not the one the
/// terminal app was started from). Their tpgid names the process group in
/// front; its leader that started last wins.
fn front_of(all: &HashMap<u32, Stat>, pid: u32, me: &Stat) -> Option<u32> {
    all.iter()
        .filter(|&(&p, s)| s.tty != 0 && s.tty != me.tty && s.tpgid > 0 && descends_from(all, p, pid))
        .flat_map(|(_, s)| all.iter().filter(move |(_, o)| o.pgrp == s.tpgid && o.tty == s.tty))
        .max_by_key(|(_, o)| o.start)
        .map(|(&p, _)| p)
}

#[cfg(target_os = "linux")]
mod imp {
    use std::collections::HashMap;
    use std::fs;

    use super::Stat;
    use crate::Process;

    fn stat(pid: u32) -> Option<Stat> {
        let text = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        // The name is in parentheses and may hold spaces: read after the
        // last ')'. Then: state ppid pgrp session tty_nr tpgid ... start (22).
        let rest = &text[text.rfind(')')? + 2..];
        let f: Vec<&str> = rest.split_whitespace().collect();
        Some(Stat {
            ppid: f.get(1)?.parse().ok()?,
            pgrp: f.get(2)?.parse().ok()?,
            tty: f.get(4)?.parse::<i64>().ok()? as u64,
            tpgid: f.get(5)?.parse().ok()?,
            start: f.get(19)?.parse().ok()?,
        })
    }

    pub fn all() -> HashMap<u32, Stat> {
        let Ok(dir) = fs::read_dir("/proc") else { return HashMap::new() };
        dir.filter_map(|e| e.ok()?.file_name().to_str()?.parse::<u32>().ok())
            .filter_map(|pid| Some((pid, stat(pid)?)))
            .collect()
    }

    pub fn process(pid: u32) -> Option<Process> {
        let name = fs::read_to_string(format!("/proc/{pid}/comm")).ok()?.trim_end().to_string();
        let command = fs::read(format!("/proc/{pid}/cmdline"))
            .map(|raw| super::split_nul(&raw))
            .unwrap_or_default();
        let exe = fs::read_link(format!("/proc/{pid}/exe")).ok();
        let cwd = fs::read_link(format!("/proc/{pid}/cwd")).ok();
        Some(Process { pid, name, command, exe, cwd })
    }
}

#[cfg(free_bsd)]
#[path = "process_bsd.rs"]
mod imp;

#[cfg(target_os = "macos")]
#[path = "process_apple.rs"]
mod imp;

#[cfg(windows)]
#[path = "process_windows.rs"]
mod imp;

#[cfg(not(has_platform))]
mod imp {
    use std::collections::HashMap;

    use super::Stat;
    use crate::Process;

    pub fn all() -> HashMap<u32, Stat> {
        HashMap::new()
    }

    pub fn process(_pid: u32) -> Option<Process> {
        None
    }
}

/// "a\0b\0c\0" → ["a", "b", "c"]. OpenBSD hands out pointers instead.
#[cfg(any(target_os = "linux", target_os = "freebsd", target_os = "dragonfly", target_os = "netbsd"))]
fn split_nul(raw: &[u8]) -> Vec<String> {
    raw.split(|&b| b == 0)
        .filter(|a| !a.is_empty())
        .map(|a| String::from_utf8_lossy(a).into_owned())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(not(windows))]
    fn row(ppid: u32, pgrp: i32, tty: u64, tpgid: i32, start: u64) -> Stat {
        Stat { ppid, pgrp, tty, tpgid, start }
    }

    /// kitty (10) runs two shells on two terminals; tab 2 runs nvim,
    /// started later than tab 1's claude.
    #[cfg(not(windows))]
    #[test]
    fn picks_the_latest_front_program() {
        let all = HashMap::from([
            (10, row(1, 10, 0, -1, 100)),
            (20, row(10, 20, 5, 30, 110)), // shell, tab 1
            (30, row(20, 30, 5, 30, 120)), // claude
            (40, row(10, 40, 6, 50, 130)), // shell, tab 2
            (50, row(40, 50, 6, 50, 140)), // nvim
            (99, row(1, 99, 7, 99, 150)),  // someone else's terminal
        ]);
        assert_eq!(front_of(&all, 10, &all[&10]), Some(50));
        assert_eq!(front_of(&all, 99, &all[&99]), None);
    }

    #[cfg(has_platform)]
    #[test]
    fn this_process() {
        let me = process(std::process::id()).unwrap();
        assert_eq!(me.pid, std::process::id());
        assert!(!me.name.is_empty());
        assert!(me.cwd.is_some());
        #[cfg(not(windows))]
        assert!(imp::all().contains_key(&std::process::id()));
    }
}
