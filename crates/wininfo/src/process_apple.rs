//! The process table on macOS, through libproc and sysctl.

use std::collections::HashMap;
use std::ffi::{c_int, c_void};
use std::path::PathBuf;
use std::ptr;

use super::Stat;
use crate::Process;

fn bsdinfo(pid: u32) -> Option<libc::proc_bsdinfo> {
    // SAFETY: proc_bsdinfo is plain data; zero is a valid value.
    let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = size_of::<libc::proc_bsdinfo>() as c_int;
    // SAFETY: info holds size bytes.
    let got = unsafe {
        libc::proc_pidinfo(pid as c_int, libc::PROC_PIDTBSDINFO, 0, (&mut info as *mut libc::proc_bsdinfo).cast(), size)
    };
    (got == size).then_some(info)
}

fn pids() -> Vec<u32> {
    // SAFETY: a size query.
    let count = unsafe { libc::proc_listallpids(ptr::null_mut(), 0) };
    if count <= 0 {
        return Vec::new();
    }
    let mut buf = vec![0 as c_int; count as usize + 64];
    let bytes = (buf.len() * size_of::<c_int>()) as c_int;
    // SAFETY: buf holds `bytes` bytes.
    let got = unsafe { libc::proc_listallpids(buf.as_mut_ptr().cast::<c_void>(), bytes) };
    buf.truncate(got.max(0) as usize);
    buf.into_iter().filter(|&p| p > 0).map(|p| p as u32).collect()
}

pub fn all() -> HashMap<u32, Stat> {
    pids()
        .into_iter()
        .filter_map(|pid| {
            let i = bsdinfo(pid)?;
            let stat = Stat {
                ppid: i.pbi_ppid,
                pgrp: i.pbi_pgid as i32,
                // NODEV is all ones.
                tty: if i.e_tdev == u32::MAX { 0 } else { i.e_tdev as u64 },
                tpgid: i.e_tpgid as i32,
                start: i.pbi_start_tvsec * 1_000_000 + i.pbi_start_tvusec,
            };
            Some((pid, stat))
        })
        .collect()
}

/// kern.procargs2: argc, the program path, padding NULs, then argv.
fn command(pid: u32) -> Vec<String> {
    let mib = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid as c_int];
    // SAFETY: a size query with no buffer.
    let mut len: libc::size_t = 0;
    if unsafe { libc::sysctl(mib.as_ptr() as *mut c_int, 3, ptr::null_mut(), &mut len, ptr::null_mut(), 0) } != 0 {
        return Vec::new();
    }
    let mut buf = vec![0u8; len];
    // SAFETY: buf holds len bytes.
    if unsafe { libc::sysctl(mib.as_ptr() as *mut c_int, 3, buf.as_mut_ptr().cast(), &mut len, ptr::null_mut(), 0) }
        != 0
        || len < 4
    {
        return Vec::new();
    }
    buf.truncate(len);
    let argc = i32::from_ne_bytes([buf[0], buf[1], buf[2], buf[3]]).max(0) as usize;
    let rest = &buf[4..];
    // Skip the program path and the NULs after it.
    let path_end = rest.iter().position(|&b| b == 0).unwrap_or(rest.len());
    let args_start = rest[path_end..].iter().position(|&b| b != 0).map_or(rest.len(), |p| path_end + p);
    rest[args_start..]
        .split(|&b| b == 0)
        .take(argc)
        .map(|a| String::from_utf8_lossy(a).into_owned())
        .collect()
}

fn cwd(pid: u32) -> Option<PathBuf> {
    // SAFETY: plain data; zero is valid.
    let mut info: libc::proc_vnodepathinfo = unsafe { std::mem::zeroed() };
    let size = size_of::<libc::proc_vnodepathinfo>() as c_int;
    // SAFETY: info holds size bytes.
    let got = unsafe {
        libc::proc_pidinfo(
            pid as c_int,
            libc::PROC_PIDVNODEPATHINFO,
            0,
            (&mut info as *mut libc::proc_vnodepathinfo).cast(),
            size,
        )
    };
    if got != size {
        return None;
    }
    let bytes: Vec<u8> =
        info.pvi_cdir.vip_path.iter().flatten().take_while(|&&c| c != 0).map(|&c| c as u8).collect();
    (!bytes.is_empty()).then(|| PathBuf::from(String::from_utf8_lossy(&bytes).into_owned()))
}

fn exe(pid: u32) -> Option<PathBuf> {
    let mut buf = [0u8; 4096];
    // SAFETY: buf holds 4096 bytes.
    let len = unsafe { libc::proc_pidpath(pid as c_int, buf.as_mut_ptr().cast(), buf.len() as u32) };
    (len > 0).then(|| PathBuf::from(String::from_utf8_lossy(&buf[..len as usize]).into_owned()))
}

pub fn process(pid: u32) -> Option<Process> {
    let mut buf = [0u8; 256];
    // SAFETY: buf holds 256 bytes.
    let len = unsafe { libc::proc_name(pid as c_int, buf.as_mut_ptr().cast(), buf.len() as u32) };
    let name = if len > 0 {
        String::from_utf8_lossy(&buf[..len as usize]).into_owned()
    } else {
        // proc_name fails for other users' processes; the table still has it.
        let info = bsdinfo(pid)?;
        info.pbi_comm.iter().take_while(|&&c| c != 0).map(|&c| c as u8 as char).collect()
    };
    Some(Process { pid, name, command: command(pid), exe: exe(pid), cwd: cwd(pid) })
}
