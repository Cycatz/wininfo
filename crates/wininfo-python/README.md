# pywininfo

wininfo is a cross-platform library for querying the active window and its foreground process on Linux (Wayland and X11), the BSDs, macOS, and Windows.

```sh
pip install pywininfo
```

```python
import wininfo

win = wininfo.active()
print(win.app_id, win.title, win.pid)      # org.mozilla.firefox Inbox - Gmail 7120
print(win.foreground())                    # in a terminal: the program running in it

wi = wininfo.Wininfo()                     # keep one for repeated calls
for w in wi.list() or []:
    print(w.active, w.app_id, w.title)
for w in wi.watch():                       # a window now, then on each change
    print(w.title)
```

See the [repository README](https://github.com/Cycatz/wininfo) for desktop notes and backend details.
