//! macOS: the frontmost app from NSWorkspace, its windows from Quartz
//! (CGWindowListCopyWindowInfo, front to back).
//!
//! Window titles of other apps need the Screen Recording permission
//! (macOS 10.15 and later). Without it, `title` is "" and everything else
//! still works.

use std::time::Duration;

use objc2::rc::autoreleasepool;
use objc2_app_kit::{NSRunningApplication, NSWorkspace};
use objc2_core_foundation::{CFDictionary, CFNumber, CFRunLoop, CFString, CFType, kCFRunLoopDefaultMode};
use objc2_core_graphics::{
    CGWindowListCopyWindowInfo, CGWindowListOption, kCGNullWindowID, kCGWindowBounds, kCGWindowLayer,
    kCGWindowName, kCGWindowNumber, kCGWindowOwnerName, kCGWindowOwnerPID,
};

use crate::{Backend, Backends, Geometry, Window};

/// One on-screen window, front to back.
struct Entry {
    id: Option<String>,
    pid: u32,
    title: String,
    owner: String,
    geometry: Option<Geometry>,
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
                let (layer, pid, name, owner, win_num, bounds) = unsafe {
                    (
                        kCGWindowLayer,
                        kCGWindowOwnerPID,
                        kCGWindowName,
                        kCGWindowOwnerName,
                        kCGWindowNumber,
                        kCGWindowBounds,
                    )
                };
                if number(&dict, layer)? != 0 {
                    return None;
                }
                Some(Entry {
                    id: number(&dict, win_num).map(|n| n.to_string()),
                    pid: number(&dict, pid)? as u32,
                    title: string(&dict, name).unwrap_or_default(),
                    owner: string(&dict, owner).unwrap_or_default(),
                    geometry: geometry(&dict, bounds),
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

    fn drain_background_runloop() {
        // On a background thread without an event loop, pump briefly so
        // NSWorkspace processes app-activation notifications. Skip on the
        // main thread to avoid firing a GUI host's timers early.
        if CFRunLoop::current() != CFRunLoop::main() {
            // SAFETY: a static from CoreFoundation.
            let mode = unsafe { kCFRunLoopDefaultMode };
            CFRunLoop::run_in_mode(mode, 0.0, false);
        }
    }

    pub fn active(&mut self) -> Option<Window> {
        if !self.enabled {
            return None;
        }
        autoreleasepool(|_| {
            Self::drain_background_runloop();

            let app = NSWorkspace::sharedWorkspace().frontmostApplication()?;
            let pid = app.processIdentifier() as u32;
            // The app's frontmost window: the first of its windows in the list.
            let entry = Self::entries().into_iter().find(|e| e.pid == pid);
            let app_name = app.localizedName().map(|n| n.to_string());
            let app_id = app
                .bundleIdentifier()
                .map(|id| id.to_string())
                .or_else(|| app_name.clone())
                .unwrap_or_default();
            let (id, title, geom) = match entry {
                Some(e) => (e.id, e.title, e.geometry),
                None => (None, String::new(), None),
            };
            self.seen = true;
            Some(Window {
                id,
                title,
                app_id,
                wm_class: None,
                app_name,
                pid: Some(pid),
                backend: Backend::Macos,
                active: true,
                geometry: geom,
                workspace: None,
                monitor: None,
                fullscreen: false,
                maximized: false,
                minimized: false,
            })
        })
    }

    pub fn list(&mut self) -> Option<Vec<Window>> {
        if !self.enabled {
            return None;
        }
        autoreleasepool(|_| {
            Self::drain_background_runloop();

            let front = NSWorkspace::sharedWorkspace().frontmostApplication().map(|a| a.processIdentifier() as u32);
            let mut first_of_front = true;
            let list = Self::entries()
                .into_iter()
                .map(|e| {
                    let active = Some(e.pid) == front && std::mem::take(&mut first_of_front);
                    Window {
                        id: e.id,
                        app_id: Self::app_id(e.pid, &e.owner),
                        wm_class: None,
                        app_name: (!e.owner.is_empty()).then_some(e.owner),
                        title: e.title,
                        pid: Some(e.pid),
                        backend: Backend::Macos,
                        active,
                        geometry: e.geometry,
                        workspace: None,
                        monitor: None,
                        fullscreen: false,
                        maximized: false,
                        minimized: false,
                    }
                })
                .collect();
            self.seen = true;
            Some(list)
        })
    }

    /// Runs the run loop meanwhile: NSWorkspace learns about app switches
    /// from notifications that are only delivered while it runs.
    pub fn wait(&mut self, interval: Duration) -> bool {
        autoreleasepool(|_| {
            // SAFETY: a static from CoreFoundation.
            let mode = unsafe { kCFRunLoopDefaultMode };
            CFRunLoop::run_in_mode(mode, interval.as_secs_f64(), false);
        });
        false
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

fn geometry(dict: &CFDictionary<CFString, CFType>, key: &CFString) -> Option<Geometry> {
    let raw = dict.get(key)?;
    let bounds = raw.downcast_ref::<CFDictionary>()?;
    // SAFETY: Quartz kCGWindowBounds is a CFDictionary with string keys X, Y, Width, Height.
    let bounds = unsafe { bounds.cast_unchecked::<CFString, CFType>() };
    let num = |k: &str| {
        let ks = CFString::from_str(k);
        bounds.get(&ks)?.downcast_ref::<CFNumber>()?.as_f64()
    };
    let x = num("X")?.round() as i32;
    let y = num("Y")?.round() as i32;
    let width = num("Width")?.round().max(0.0) as u32;
    let height = num("Height")?.round().max(0.0) as u32;
    Some(Geometry { x, y, width, height })
}
