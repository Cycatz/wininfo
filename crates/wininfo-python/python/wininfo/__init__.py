"""Which window is active, on any desktop.

    >>> import wininfo
    >>> win = wininfo.active()
    >>> win.app_id, win.title
    ('org.mozilla.firefox', 'Inbox - Gmail')
    >>> win.foreground().name
    'firefox'

Keep a `Wininfo()` for repeated calls, `list()`, and `watch()`.
"""

from ._wininfo import Process, Watch, Window, Wininfo, __version__, active, foreground, process

__all__ = ["Process", "Watch", "Window", "Wininfo", "__version__", "active", "foreground", "process"]
