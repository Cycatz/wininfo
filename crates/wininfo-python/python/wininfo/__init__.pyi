from collections.abc import Iterator
from typing import Literal, Optional

Backend = Literal["kde", "wlr", "gnome", "x11", "macos", "windows"]

__version__: str

class Geometry:
    x: int
    y: int
    width: int
    height: int

class Window:
    """A window, as one backend sees it."""
    id: Optional[str]
    title: str
    """"" when unknown. On macOS, needs the Screen Recording permission."""
    app_id: str
    """The Wayland app id, X11 / GNOME WM class, macOS bundle id, or Windows program name."""
    app_name: Optional[str]
    pid: Optional[int]
    """None when the backend gives none (wlroots)."""
    backend: Backend
    active: bool
    geometry: Optional[Geometry]
    workspace: Optional[str]
    monitor: Optional[str]
    fullscreen: bool
    maximized: bool
    minimized: bool
    def foreground(self) -> Optional[Process]:
        """The program in front for this window's pid; see `foreground()`."""

class Process:
    pid: int
    name: str
    """Short name, e.g. "nvim"."""
    command: list[str]
    exe: Optional[str]
    cwd: Optional[str]

class Watch(Iterator[Window]):
    def __next__(self) -> Window: ...

class Wininfo:
    """The active window, and every window, on this desktop. Use it from
    the thread that made it."""
    def __init__(self, backends: Optional[list[Backend]] = None) -> None: ...
    def active(self) -> Optional[Window]: ...
    def list(self) -> Optional[list[Window]]: ...
    def backends(self) -> list[Backend]: ...
    def watch(self, interval: float = 2.0) -> Watch:
        """Yields the active window now, then on each change. Stops on Ctrl+C."""

def active() -> Optional[Window]: ...
def foreground(pid: int) -> Optional[Process]:
    """For a terminal's pid, the program running in it, such as nvim."""
def process(pid: int) -> Optional[Process]: ...
