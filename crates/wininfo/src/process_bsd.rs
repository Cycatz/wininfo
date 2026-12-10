//! The process table on the BSDs, through sysctl(3). No /proc needed.
//!
//! - FreeBSD, DragonFly: kern.proc.proc / kern.proc.all, kern.proc.args,
//!   kern.proc.cwd.
//! - NetBSD: kern.proc2, kern.proc_args (argv); the folder from procfs
//!   when it is mounted.
//! - OpenBSD: kern.proc, kern.proc_args (argv), kern.proc_cwd.

use std::collections::HashMap;
use std::ffi::{c_char, c_int};
use std::path::PathBuf;
use std::ptr;

use super::Stat;
use crate::Process;

/// Reads a sysctl value, growing the buffer if the table grows meanwhile.
fn sysctl(mib: &[c_int]) -> Option<Vec<u8>> {
    for _ in 0..4 {
        let mut len: libc::size_t = 0;
        // SAFETY: a size query, no buffer.
        let rc = unsafe {
            libc::sysctl(mib.as_ptr(), mib.len() as _, ptr::null_mut(), &mut len, ptr::null_mut(), 0)
        };
        if rc != 0 {
            return None;
        }
        len += len / 8 + 64;
        let mut buf = vec![0u8; len];
        // SAFETY: buf holds len bytes; the kernel writes at most len.
        let rc = unsafe {
            libc::sysctl(mib.as_ptr(), mib.len() as _, buf.as_mut_ptr().cast(), &mut len, ptr::null_mut(), 0)
        };
        if rc == 0 {
            buf.truncate(len);
            return Some(buf);
        }
        if std::io::Error::last_os_error().raw_os_error() != Some(libc::ENOMEM) {
            return None;
        }
    }
    None
}

/// The entries of a sysctl table of `T`.
fn table<T: Copy>(mib: &[c_int]) -> Vec<T> {
    let Some(buf) = sysctl(mib) else { return Vec::new() };
    buf.chunks_exact(size_of::<T>())
        // SAFETY: the kernel filled whole T records; read_unaligned because
        // a Vec<u8> is only byte-aligned.
        .map(|c| unsafe { ptr::read_unaligned(c.as_ptr().cast::<T>()) })
        .collect()
}

fn comm(name: &[c_char]) -> String {
    // The kernel's name field ends at the first NUL.
    let bytes: Vec<u8> = name.iter().take_while(|&&c| c != 0).map(|&c| c as u8).collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

/// The kernel's "no terminal" is all ones; ours is 0.
fn tty(dev: u64, none: u64) -> u64 {
    if dev == none { 0 } else { dev }
}

// ---- FreeBSD ----

#[cfg(target_os = "freebsd")]
fn entries() -> Vec<(u32, Stat, String)> {
    let mib = [libc::CTL_KERN, libc::KERN_PROC, libc::KERN_PROC_PROC, 0];
    table::<libc::kinfo_proc>(&mib)
        .into_iter()
        .map(|k| {
            let stat = Stat {
                ppid: k.ki_ppid as u32,
                pgrp: k.ki_pgid,
                tty: tty(k.ki_tdev, u64::MAX),
                tpgid: k.ki_tpgid,
                start: k.ki_start.tv_sec as u64 * 1_000_000 + k.ki_start.tv_usec as u64,
            };
            (k.ki_pid as u32, stat, comm(&k.ki_comm))
        })
        .collect()
}

#[cfg(target_os = "dragonfly")]
fn entries() -> Vec<(u32, Stat, String)> {
    // No trailing argument: DragonFly answers EINVAL to KERN_PROC_ALL with one.
    let mib = [libc::CTL_KERN, libc::KERN_PROC, libc::KERN_PROC_ALL];
    table::<libc::kinfo_proc>(&mib)
        .into_iter()
        .map(|k| {
            let stat = Stat {
                ppid: k.kp_ppid as u32,
                pgrp: k.kp_pgid,
                tty: tty(k.kp_tdev as u64, libc::dev_t::MAX as u64),
                tpgid: k.kp_tpgid,
                start: k.kp_start.tv_sec as u64 * 1_000_000 + k.kp_start.tv_usec as u64,
            };
            (k.kp_pid as u32, stat, comm(&k.kp_comm))
        })
        .collect()
}

#[cfg(any(target_os = "freebsd", target_os = "dragonfly"))]
fn command(pid: u32) -> Vec<String> {
    let mib = [libc::CTL_KERN, libc::KERN_PROC, libc::KERN_PROC_ARGS, pid as c_int];
    sysctl(&mib).map(|raw| super::split_nul(&raw)).unwrap_or_default()
}

#[cfg(target_os = "freebsd")]
fn cwd(pid: u32) -> Option<PathBuf> {
    let mib = [libc::CTL_KERN, libc::KERN_PROC, libc::KERN_PROC_CWD, pid as c_int];
    let file = table::<libc::kinfo_file>(&mib).into_iter().next()?;
    path(&file.kf_path)
}

#[cfg(target_os = "dragonfly")]
fn cwd(pid: u32) -> Option<PathBuf> {
    // DragonFly returns the path itself.
    let mib = [libc::CTL_KERN, libc::KERN_PROC, libc::KERN_PROC_CWD, pid as c_int];
    nul_path(&sysctl(&mib)?)
}

// ---- NetBSD and OpenBSD ----

#[cfg(target_os = "netbsd")]
type Kinfo = libc::kinfo_proc2;
#[cfg(target_os = "netbsd")]
const PROC_TABLE: c_int = libc::KERN_PROC2;

#[cfg(target_os = "openbsd")]
type Kinfo = libc::kinfo_proc;
#[cfg(target_os = "openbsd")]
const PROC_TABLE: c_int = libc::KERN_PROC;

#[cfg(any(target_os = "netbsd", target_os = "openbsd"))]
fn entries() -> Vec<(u32, Stat, String)> {
    // These tables take the record size and count in the name itself.
    let size = size_of::<Kinfo>() as c_int;
    let mut mib = [libc::CTL_KERN, PROC_TABLE, libc::KERN_PROC_ALL, 0, size, 0];
    let mut len: libc::size_t = 0;
    // SAFETY: a size query, no buffer.
    let rc = unsafe { libc::sysctl(mib.as_ptr(), 6, ptr::null_mut(), &mut len, ptr::null_mut(), 0) };
    if rc != 0 {
        return Vec::new();
    }
    mib[5] = (len / size as usize + 16) as c_int;
    table::<Kinfo>(&mib)
        .into_iter()
        .map(|k| {
            let stat = Stat {
                ppid: k.p_ppid as u32,
                pgrp: k.p__pgid,
                tty: tty(k.p_tdev as u64, u32::MAX as u64),
                tpgid: k.p_tpgid,
                start: k.p_ustart_sec as u64 * 1_000_000 + k.p_ustart_usec as u64,
            };
            (k.p_pid as u32, stat, comm(&k.p_comm))
        })
        .collect()
}

#[cfg(target_os = "netbsd")]
fn command(pid: u32) -> Vec<String> {
    let mib = [libc::CTL_KERN, libc::KERN_PROC_ARGS, pid as c_int, libc::KERN_PROC_ARGV];
    sysctl(&mib).map(|raw| super::split_nul(&raw)).unwrap_or_default()
}

#[cfg(target_os = "openbsd")]
fn command(pid: u32) -> Vec<String> {
    // OpenBSD returns a NULL-ended array of pointers into the same buffer.
    let mib = [libc::CTL_KERN, libc::KERN_PROC_ARGS, pid as c_int, libc::KERN_PROC_ARGV];
    let Some(buf) = sysctl(&mib) else { return Vec::new() };
    let base = buf.as_ptr() as usize;
    let end = base + buf.len();
    let mut out = Vec::new();
    for slot in buf.chunks_exact(size_of::<usize>()) {
        let p = usize::from_ne_bytes(slot.try_into().unwrap());
        if p == 0 || p < base || p >= end {
            break;
        }
        // SAFETY: p points into buf, which outlives this loop, and the
        // kernel NUL-terminates each argument.
        let arg = unsafe { std::ffi::CStr::from_ptr(p as *const c_char) };
        out.push(arg.to_string_lossy().into_owned());
    }
    out
}

#[cfg(target_os = "netbsd")]
fn cwd(pid: u32) -> Option<PathBuf> {
    std::fs::read_link(format!("/proc/{pid}/cwd")).ok()
}

#[cfg(target_os = "openbsd")]
fn cwd(pid: u32) -> Option<PathBuf> {
    let mib = [libc::CTL_KERN, libc::KERN_PROC_CWD, pid as c_int];
    nul_path(&sysctl(&mib)?)
}

// ---- shared ----

#[cfg(target_os = "freebsd")]
fn path(raw: &[c_char]) -> Option<PathBuf> {
    let s = comm(raw);
    (!s.is_empty()).then(|| PathBuf::from(s))
}

#[cfg(any(target_os = "dragonfly", target_os = "openbsd"))]
fn nul_path(raw: &[u8]) -> Option<PathBuf> {
    let s = std::ffi::CStr::from_bytes_until_nul(raw).ok()?.to_string_lossy().into_owned();
    (!s.is_empty()).then(|| PathBuf::from(s))
}

pub fn all() -> HashMap<u32, Stat> {
    entries().into_iter().map(|(pid, stat, _)| (pid, stat)).collect()
}

fn exe(pid: u32, cmd: &[String]) -> Option<PathBuf> {
    #[cfg(target_os = "freebsd")]
    {
        let mib = [libc::CTL_KERN, libc::KERN_PROC, libc::KERN_PROC_PATHNAME, pid as c_int];
        if let Some(raw) = sysctl(&mib)
            && let Ok(cstr) = std::ffi::CStr::from_bytes_until_nul(&raw)
        {
            let s = cstr.to_string_lossy().into_owned();
            if !s.is_empty() {
                return Some(PathBuf::from(s));
            }
        }
    }
    #[cfg(target_os = "netbsd")]
    {
        if let Ok(p) = std::fs::read_link(format!("/proc/{pid}/exe")) {
            return Some(p);
        }
    }
    let _ = pid;
    cmd.first().filter(|s| s.starts_with('/')).map(PathBuf::from)
}

pub fn process(pid: u32) -> Option<Process> {
    let name = entries().into_iter().find(|(p, ..)| *p == pid)?.2;
    let cmd = command(pid);
    let exe_path = exe(pid, &cmd);
    Some(Process { pid, name, command: cmd, exe: exe_path, cwd: cwd(pid) })
}
