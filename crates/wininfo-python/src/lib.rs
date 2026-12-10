//! The `wininfo` Python module. See python/wininfo/__init__.pyi.

use std::time::Duration;

use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use wininfo_core as core;

/// A window, as one backend sees it.
#[pyclass(frozen, module = "wininfo", eq)]
#[derive(Clone, PartialEq)]
struct Window {
    #[pyo3(get)]
    title: String,
    #[pyo3(get)]
    app_id: String,
    #[pyo3(get)]
    pid: Option<u32>,
    #[pyo3(get)]
    backend: &'static str,
    #[pyo3(get)]
    active: bool,
}

#[pymethods]
impl Window {
    fn __repr__(&self) -> String {
        format!(
            "Window(title={:?}, app_id={:?}, pid={}, backend={:?}, active={})",
            self.title,
            self.app_id,
            self.pid.map_or("None".into(), |p| p.to_string()),
            self.backend,
            if self.active { "True" } else { "False" },
        )
    }

    /// The program in front for this window's pid; see `foreground()`.
    fn foreground(&self) -> Option<Process> {
        self.pid.and_then(core::foreground).map(Process::from)
    }
}

impl From<core::Window> for Window {
    fn from(w: core::Window) -> Self {
        Window { title: w.title, app_id: w.app_id, pid: w.pid, backend: w.backend.name(), active: w.active }
    }
}

/// A process: its name, command line, and working folder.
#[pyclass(frozen, module = "wininfo", eq)]
#[derive(Clone, PartialEq)]
struct Process {
    #[pyo3(get)]
    pid: u32,
    #[pyo3(get)]
    name: String,
    #[pyo3(get)]
    command: Vec<String>,
    #[pyo3(get)]
    cwd: Option<String>,
}

#[pymethods]
impl Process {
    fn __repr__(&self) -> String {
        format!(
            "Process(pid={}, name={:?}, command={:?}, cwd={})",
            self.pid,
            self.name,
            self.command,
            self.cwd.as_ref().map_or("None".into(), |c| format!("{c:?}")),
        )
    }
}

impl From<core::Process> for Process {
    fn from(p: core::Process) -> Self {
        Process {
            pid: p.pid,
            name: p.name,
            command: p.command,
            cwd: p.cwd.map(|c| c.to_string_lossy().into_owned()),
        }
    }
}

/// The active window, and every window, on this desktop.
///
/// Keep one and reuse it: it holds connections to the desktop. Use it
/// from the thread that made it.
#[pyclass(unsendable, module = "wininfo")]
struct Wininfo {
    inner: core::Wininfo,
}

fn parse_backends(names: Option<Vec<String>>) -> PyResult<Option<core::Backends>> {
    let Some(names) = names else { return Ok(None) };
    names
        .iter()
        .map(|n| {
            core::Backend::from_name(n).ok_or_else(|| {
                PyValueError::new_err(format!("unknown backend {n:?}; use kde, wlr, gnome, x11, macos, windows"))
            })
        })
        .collect::<PyResult<core::Backends>>()
        .map(Some)
}

#[pymethods]
impl Wininfo {
    /// `backends`: only these, e.g. ["kde", "x11"]. Naming backends also
    /// skips the session checks (X11 alone reads X11 even under Wayland).
    #[new]
    #[pyo3(signature = (backends=None))]
    fn new(backends: Option<Vec<String>>) -> PyResult<Self> {
        let inner = match parse_backends(backends)? {
            Some(set) => core::Wininfo::with_backends(set),
            None => core::Wininfo::new(),
        };
        Ok(Wininfo { inner })
    }

    /// The active window, or None if no backend knows it.
    fn active(&mut self) -> Option<Window> {
        self.inner.active().map(Window::from)
    }

    /// Every window the first working backend knows, or None.
    fn list(&mut self) -> Option<Vec<Window>> {
        self.inner.list().map(|l| l.into_iter().map(Window::from).collect())
    }

    /// The backends that answered so far, e.g. ["kde"].
    fn backends(&self) -> Vec<&'static str> {
        self.inner.backends_seen().iter().map(|b| b.name()).collect()
    }

    /// Yields the active window now, then each time it changes (another
    /// window, or a new title). Wayland wakes it at once; other backends
    /// are asked every `interval` seconds. Stops on Ctrl+C.
    #[pyo3(signature = (interval=2.0))]
    fn watch(slf: Py<Self>, interval: f64) -> PyResult<Watch> {
        if !(interval > 0.0 && interval.is_finite()) {
            return Err(PyValueError::new_err("interval must be a positive number of seconds"));
        }
        Ok(Watch { wi: slf, interval: Duration::from_secs_f64(interval), last: None })
    }
}

#[pyclass(unsendable, module = "wininfo")]
struct Watch {
    wi: Py<Wininfo>,
    interval: Duration,
    last: Option<core::Window>,
}

#[pymethods]
impl Watch {
    fn __iter__(slf: PyRef<'_, Self>) -> PyRef<'_, Self> {
        slf
    }

    fn __next__(&mut self, py: Python<'_>) -> PyResult<Window> {
        // Short waits, so Ctrl+C is noticed quickly.
        let step = self.interval.min(Duration::from_millis(200));
        let mut waited = Duration::ZERO;
        let mut wi = self.wi.borrow_mut(py);
        loop {
            py.check_signals()?;
            if waited.is_zero() || waited >= self.interval {
                waited = Duration::ZERO;
                if let Some(now) = wi.inner.active()
                    && self.last.as_ref() != Some(&now)
                {
                    self.last = Some(now.clone());
                    return Ok(now.into());
                }
            }
            wi.inner.wait(step);
            waited += step;
        }
    }
}

/// The active window, with a fresh connection each call. For repeated
/// calls, keep a `Wininfo()` instead.
#[pyfunction]
fn active() -> Option<Window> {
    core::Wininfo::new().active().map(Window::from)
}

/// The process in front for a window's pid: for a terminal, the program
/// running in it, such as nvim. For any other pid, that process.
#[pyfunction]
fn foreground(pid: u32) -> Option<Process> {
    core::foreground(pid).map(Process::from)
}

/// The facts for exactly this pid.
#[pyfunction]
fn process(pid: u32) -> Option<Process> {
    core::process(pid).map(Process::from)
}

#[pymodule]
fn _wininfo(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_class::<Window>()?;
    m.add_class::<Process>()?;
    m.add_class::<Wininfo>()?;
    m.add_class::<Watch>()?;
    m.add_function(wrap_pyfunction!(active, m)?)?;
    m.add_function(wrap_pyfunction!(foreground, m)?)?;
    m.add_function(wrap_pyfunction!(process, m)?)?;
    m.add("__version__", env!("CARGO_PKG_VERSION"))?;
    Ok(())
}
