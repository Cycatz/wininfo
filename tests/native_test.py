#!/usr/bin/env python3
"""Checks wininfo on the desktop it runs on: Windows or macOS.

Opens a small Tk window, then checks that wininfo sees it:
  - `active` names some window, from the right backend;
  - `list` holds a window of our process;
  - `proc` describes our process.

On macOS, window titles need the Screen Recording permission, which CI
machines may lack, so an empty title is accepted there.

    python3 tests/native_test.py --wininfo target/release/wininfo
"""

import argparse
import json
import os
import subprocess
import sys
import time
import tkinter

TITLE = "wininfo test window"
BACKEND = {"win32": "windows", "darwin": "macos"}.get(sys.platform)


def run(wininfo, *args):
    out = subprocess.run([wininfo, *args], capture_output=True, text=True, timeout=30)
    if out.returncode != 0:
        raise SystemExit(f"FAIL: wininfo {' '.join(args)}: {out.stderr.strip()}")
    return [json.loads(line) for line in out.stdout.splitlines() if line.strip()]


def check(name, ok, detail=""):
    print(f"{'ok  ' if ok else 'FAIL'} {name}{': ' + detail if detail else ''}")
    if not ok:
        raise SystemExit(1)


def quartz_windows():
    """Prints what Quartz itself lists, to tell a wininfo bug from a
    machine that shows no windows."""
    script = (
        "ObjC.import('CoreGraphics');"
        "var l = ObjC.deepUnwrap(ObjC.castRefToObject($.CGWindowListCopyWindowInfo(0, 0))) || [];"
        "JSON.stringify(l.map(w => [w.kCGWindowOwnerName, w.kCGWindowOwnerPID,"
        " w.kCGWindowLayer, w.kCGWindowIsOnscreen]))"
    )
    out = subprocess.run(["osascript", "-l", "JavaScript", "-e", script], capture_output=True, text=True)
    print(f"Quartz, all windows (pid {os.getpid()} is us): {out.stdout.strip() or out.stderr.strip()}")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--wininfo", default="target/release/wininfo")
    wininfo = os.path.abspath(parser.parse_args().wininfo)
    if BACKEND is None:
        raise SystemExit("run this on Windows or macOS; Linux uses session_test.py")

    root = tkinter.Tk()
    root.title(TITLE)
    root.geometry("320x120")
    tkinter.Label(root, text=TITLE).pack()
    root.lift()
    # On macOS, -topmost puts the window in the floating layer (layer 3),
    # which wininfo skips because it lists normal windows (layer 0).
    if BACKEND == "windows":
        root.attributes("-topmost", True)
    root.focus_force()
    for _ in range(30):  # let the window reach the screen
        root.update()
        time.sleep(0.1)

    me = os.getpid()
    (active,) = run(wininfo, "active", "-n")
    check("active", active["backend"] == BACKEND, f"{active['backend']}|{active['app_id']}|{active['title']}")

    try:
        windows = run(wininfo, "list", "-n")
    except SystemExit:
        if BACKEND == "macos":
            quartz_windows()
        raise
    ours = [w for w in windows if w["pid"] == me]
    check("list has our window", bool(ours), f"{len(windows)} windows")
    title = ours[0]["title"]
    if BACKEND == "macos" and title == "":
        print("ok   title hidden (no Screen Recording permission)")
    else:
        check("title", title == TITLE, repr(title))

    # A child that waits, as a shell's program would. Windows picks the
    # newest program under the window's process; macOS, like Linux, looks
    # for a terminal, and our process has none, so it names us.
    child = subprocess.Popen([sys.executable, "-c", "import time; time.sleep(60)"])
    time.sleep(1)
    (proc,) = run(wininfo, "proc", str(me))
    want = child.pid if BACKEND == "windows" else me
    child.kill()
    check("proc", proc["pid"] == want and "python" in proc["name"].lower(), f"{proc['pid']} {proc['name']}")

    try:
        import wininfo as binding
    except ImportError:
        print("skip python binding (not installed)")
    else:
        wi = binding.Wininfo()
        check("python active", (wi.active() or binding.Window).backend == BACKEND)
        mine = [w for w in wi.list() or [] if w.pid == me]
        check("python list has our window", bool(mine))
        check("python process", binding.process(me).pid == me)
    root.destroy()
    print(f"PASS ({BACKEND})")


if __name__ == "__main__":
    main()
