//! macOS: the frontmost app from NSWorkspace, its windows from Quartz
//! (CGWindowListCopyWindowInfo, front to back).
//!
//! Window titles of other apps need the Screen Recording permission
//! (macOS 10.15 and later). Without it, `title` is "" and everything else
//! still works.

use std::time::Duration;

use objc2_app_kit::{NSRunningApplication, NSWorkspace};
use objc2_core_foundation::{CFDictionary, CFNumber, CFRunLoop, CFString, CFType, kCFRunLoopDefaultMode};
use objc2_core_graphics::{
    CGWindowListCopyWindowInfo, CGWindowListOption, kCGNullWindowID, kCGWindowLayer, kCGWindowName,
    kCGWindowOwnerName, kCGWindowOwnerPID,
};

use crate::{Backend, Backends, Window};

/// One on-screen window, front to back.
struct Entry {
    pid: u32,
    title: String,
    owner: String,
}

pub(crate) struct Platform {
    enabled: bool,
    seen: bool,
}

impl Platform {
    pub fn new(backends: Backends, _explicit: bool, _connect: bool) -> Platform {
        Platform { enabled: backends.contains(Backend::Macos), seen: false }
    }

    pub fn dispatch(&mut self) {}

    /// Normal app windows (layer 0) on screen, front to back.
    fn entries() -> Vec<Entry> {
        let option = CGWindowListOption::OptionOnScreenOnly | CGWindowListOption::ExcludeDesktopElements;
        let Some(list) = CGWindowListCopyWindowInfo(option, kCGNullWindowID) else {
            return Vec::new();
        };
        // SAFETY: Quartz documents the list as an array of dictionaries
        // with string keys.
        let list = unsafe { list.cast_unchecked::<CFDictionary<CFString, CFType>>() };
        (0..list.len())
            .filter_map(|i| list.get(i))
            .filter_map(|dict| {
                // SAFETY: the keys are Quartz's own constants.
                let (layer, pid, name, owner) =
                    unsafe { (kCGWindowLayer, kCGWindowOwnerPID, kCGWindowName, kCGWindowOwnerName) };
                if number(&dict, layer)? != 0 {
                    return None;
                }
                Some(Entry {
                    pid: number(&dict, pid)? as u32,
                    title: string(&dict, name).unwrap_or_default(),
                    owner: string(&dict, owner).unwrap_or_default(),
                })
            })
            .collect()
    }

    fn app_id(pid: u32, owner: &str) -> String {
        NSRunningApplication::runningApplicationWithProcessIdentifier(pid as libc::pid_t)
            .and_then(|app| app.bundleIdentifier())
            .map(|id| id.to_string())
            .unwrap_or_else(|| owner.to_string())
    }

    pub fn active(&mut self) -> Option<Window> {
        if !self.enabled {
            return None;
        }
        let app = NSWorkspace::sharedWorkspace().frontmostApplication()?;
        let pid = app.processIdentifier() as u32;
        // The app's frontmost window: the first of its windows in the list.
        let title = Self::entries().into_iter().find(|e| e.pid == pid).map(|e| e.title).unwrap_or_default();
        let app_id = app
            .bundleIdentifier()
            .map(|id| id.to_string())
            .or_else(|| app.localizedName().map(|n| n.to_string()))
            .unwrap_or_default();
        self.seen = true;
        Some(Window { title, app_id, pid: Some(pid), backend: Backend::Macos, active: true })
    }

    pub fn list(&mut self) -> Option<Vec<Window>> {
        if !self.enabled {
            return None;
        }
        let front = NSWorkspace::sharedWorkspace().frontmostApplication().map(|a| a.processIdentifier() as u32);
        let mut first_of_front = true;
        let list = Self::entries()
            .into_iter()
            .map(|e| {
                let active = Some(e.pid) == front && std::mem::take(&mut first_of_front);
                Window {
                    app_id: Self::app_id(e.pid, &e.owner),
                    title: e.title,
                    pid: Some(e.pid),
                    backend: Backend::Macos,
                    active,
                }
            })
            .collect();
        self.seen = true;
        Some(list)
    }

    /// Runs the run loop meanwhile: NSWorkspace learns about app switches
    /// from notifications that are only delivered while it runs.
    pub fn wait(&mut self, interval: Duration) {
        // SAFETY: a static from CoreFoundation.
        let mode = unsafe { kCFRunLoopDefaultMode };
        CFRunLoop::run_in_mode(mode, interval.as_secs_f64(), false);
    }

    pub fn seen(&self) -> Vec<Backend> {
        if self.seen { vec![Backend::Macos] } else { Vec::new() }
    }
}

fn number(dict: &CFDictionary<CFString, CFType>, key: &CFString) -> Option<i64> {
    dict.get(key)?.downcast_ref::<CFNumber>()?.as_i64()
}

fn string(dict: &CFDictionary<CFString, CFType>, key: &CFString) -> Option<String> {
    Some(dict.get(key)?.downcast_ref::<CFString>()?.to_string())
}
