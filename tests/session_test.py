#!/usr/bin/env python3
"""Starts one desktop without a screen, opens a test window, and checks
what wininfo reports about it.

    tests/session_test.py DESKTOP [--wininfo PATH] [--python PYTHON]

With --python, also checks the Python binding: PYTHON must be a Python
that can `import wininfo`.

DESKTOP is kde, sway, labwc, gnome, or x11. Needs that desktop's
compositor, plus foot (Wayland) or Xvfb, openbox, and xterm (X11). CI
installs them; see .github/workflows/ci.yml. Standard library only.
"""

from __future__ import annotations

import argparse
import os
import select
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
import time
from pathlib import Path

TITLE = "wininfo test window"
SECOND_TITLE = "wininfo second window"
APP_ID = "wininfo.test"
X11_CLASS = "WininfoTest"
GNOME_EXTENSION = "focused-window-dbus@flexagoon.com"


class Fail(Exception):
    pass


class Session:
    """One headless desktop in a private runtime folder, so the test never
    touches a real session."""

    def __init__(self, desktop: str, wininfo: Path, python: Path | None = None) -> None:
        self.python = python
        self.desktop = desktop
        self.wininfo = wininfo
        self.runtime = Path(tempfile.mkdtemp(prefix="wininfo-test-"))
        self.runtime.chmod(0o700)
        self.log = open(self.runtime / "desktop.log", "w")
        self.procs: list[subprocess.Popen] = []
        self.env = {
            k: v
            for k, v in os.environ.items()
            if k not in ("WAYLAND_DISPLAY", "DISPLAY", "XDG_CURRENT_DESKTOP", "XDG_SESSION_TYPE")
        }
        self.env["XDG_RUNTIME_DIR"] = str(self.runtime)
        # What the test window should look like through each backend.
        self.backend = desktop
        self.app_id = APP_ID
        self.has_pid = True

    # -- helpers -------------------------------------------------------

    def spawn(self, *cmd: str, **env: str) -> None:
        # Own session, no input: KWin dies when it shares the caller's
        # terminal session, and close() can then stop each whole group.
        self.procs.append(
            subprocess.Popen(
                cmd,
                env={**self.env, **env},
                stdin=subprocess.DEVNULL,
                stdout=self.log,
                stderr=subprocess.STDOUT,
                start_new_session=True,
            )
        )

    def run(self, *cmd: str, timeout: float = 10) -> subprocess.CompletedProcess:
        return subprocess.run(cmd, env=self.env, capture_output=True, text=True, timeout=timeout)

    def wait_for(self, seconds: float, check) -> bool:
        end = time.monotonic() + seconds
        while time.monotonic() < end:
            if check():
                return True
            time.sleep(0.1)
        return False

    def wayland_socket(self) -> str | None:
        names = sorted(p.name for p in self.runtime.glob("wayland-*") if p.is_socket())
        return names[0] if names else None

    def accepts(self, path: Path) -> bool:
        """The socket file appears before the compositor listens on it."""
        with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as sock:
            try:
                sock.connect(str(path))
                return True
            except OSError:
                return False

    def use_new_wayland_socket(self, name: str, seconds: float = 20) -> None:
        def ready() -> bool:
            found = self.wayland_socket()
            return bool(found) and self.accepts(self.runtime / found)

        if not self.wait_for(seconds, ready):
            raise Fail(f"{name} did not start")
        self.env["WAYLAND_DISPLAY"] = self.wayland_socket()

    def wininfo_out(self, *args: str) -> str:
        result = self.run(str(self.wininfo), *args)
        return result.stdout.strip() if result.returncode == 0 else ""

    # -- desktops ------------------------------------------------------

    def start(self) -> None:
        getattr(self, f"start_{self.desktop}")()
        if self.desktop != "x11":
            self.spawn("foot", "--app-id", APP_ID, "--title", TITLE, "sleep", "600")

    def start_kde(self) -> None:
        # KWin lists windows only for programs whose .desktop file asks for
        # it, matched by the exact executable path.
        apps = self.runtime / "share" / "applications"
        apps.mkdir(parents=True)
        allowed = [self.wininfo]
        if self.python:
            # KWin checks the running executable: the interpreter itself.
            allowed.append(Path(os.path.realpath(self.python)))
        for i, exe in enumerate(allowed):
            (apps / f"wininfo-test-{i}.desktop").write_text(
                "[Desktop Entry]\nType=Application\nName=wininfo test\n"
                f"Exec={exe}\nNoDisplay=true\n"
                "X-KDE-Wayland-Interfaces=org_kde_plasma_window_management\n"
            )
        self.env["XDG_DATA_DIRS"] = f"{self.runtime / 'share'}:{self.env.get('XDG_DATA_DIRS', '/usr/local/share:/usr/share')}"
        # Keep the usual cache folder: KWin was killed at times with a new,
        # empty one. The extra data folder gets its own cache file anyway.
        self.run("kbuildsycoca6", timeout=60)
        self.spawn("kwin_wayland", "--virtual", "--no-lockscreen", "--socket", "wayland-test")
        self.use_new_wayland_socket("KWin")

    def start_wlroots(self, name: str, *cmd: str) -> None:
        self.spawn(*cmd, WLR_BACKENDS="headless", WLR_RENDERER="pixman", WLR_LIBINPUT_NO_DEVICES="1")
        self.use_new_wayland_socket(name)
        self.backend, self.has_pid = "wlr", False

    def start_sway(self) -> None:
        config = self.runtime / "sway.conf"
        config.write_text("output HEADLESS-1 resolution 1024x768\n")
        self.start_wlroots("Sway", "sway", "-c", str(config))

    def start_labwc(self) -> None:
        config = self.runtime / "labwc"
        config.mkdir()
        self.start_wlroots("labwc", "labwc", "-C", str(config))

    def start_gnome(self) -> None:
        # GNOME needs the Focused Window D-Bus extension, installed by CI;
        # enable it before GNOME Shell starts.
        self.env["XDG_CURRENT_DESKTOP"] = "GNOME"
        self.run("gsettings", "set", "org.gnome.shell", "disable-extension-version-validation", "true")
        self.run("gsettings", "set", "org.gnome.shell", "enabled-extensions", f"['{GNOME_EXTENSION}']")
        self.run("gsettings", "set", "org.gnome.shell", "welcome-dialog-last-shown-version", "999")
        self.spawn("gnome-shell", "--headless", "--wayland", "--no-x11", "--virtual-monitor", "1024x768")
        self.use_new_wayland_socket("GNOME Shell", seconds=40)
        # Wait for the extension on D-Bus (that means GNOME Shell finished
        # startup), then leave the startup overview so foot can take focus.
        ext = (
            "gdbus", "call", "--session",
            "-d", "org.gnome.Shell", "-o", "/org/gnome/shell/extensions/FocusedWindow",
            "-m", "org.gnome.shell.extensions.FocusedWindow.Get",
        )
        if not self.wait_for(20, lambda: self.run(*ext).returncode == 0):
            raise Fail("Focused Window extension did not answer on D-Bus")
        self.leave_gnome_overview()

    def leave_gnome_overview(self) -> None:
        self.run(
            "gdbus", "call", "--session",
            "-d", "org.gnome.Shell", "-o", "/org/gnome/Shell",
            "-m", "org.freedesktop.DBus.Properties.Set",
            "org.gnome.Shell", "OverviewActive", "<false>",
        )

    def start_x11(self) -> None:
        self.spawn("Xvfb", ":77", "-screen", "0", "1024x768x24")
        self.env.update(DISPLAY=":77", XDG_SESSION_TYPE="x11")
        if not self.wait_for(20, lambda: self.run("xdpyinfo").returncode == 0):
            raise Fail("Xvfb did not start")
        self.spawn("openbox")
        time.sleep(1)
        self.spawn("xterm", "-T", TITLE, "-class", X11_CLASS, "-e", "sleep", "600")
        self.app_id = X11_CLASS

    # -- checks --------------------------------------------------------

    def check(self) -> None:
        want = f"{self.backend}|{self.app_id}|{TITLE}"
        got = ""

        def active_matches() -> bool:
            nonlocal got
            if self.desktop == "gnome":
                # Startup animation can open the overview after start_gnome.
                self.leave_gnome_overview()
            got = self.wininfo_out("-n", "-f", "{backend}|{app_id}|{title}")
            return got == want

        # The new window gets focus; give the desktop a moment.
        if not self.wait_for(10, active_matches):
            raise Fail(f"active: expected {want!r}, got {got!r}")
        print(f"ok   active: {got}")

        pid = int(self.wininfo_out("-n", "-f", "{pid}") or 0)
        if self.has_pid:
            if pid <= 0:
                raise Fail(f"expected a pid, got {pid}")
            program = self.wininfo_out("-f", "{program}")
            if program != "sleep":
                raise Fail(f"program in front: expected 'sleep', got {program!r}")
            print(f"ok   pid {pid}, program in front: {program}")
        else:
            print(f"ok   no pid (expected for {self.desktop})")

        if self.desktop == "gnome":
            print("skip list (needs the Window Calls extension on GNOME)")
        else:
            rows = self.wininfo_out("list", "-n", "-f", "{active}|{title}").splitlines()
            if f"1|{TITLE}" not in rows:
                raise Fail(f"list: the test window is missing or not active: {rows}")
            print("ok   list")

        try:
            watch = self.run(str(self.wininfo), "watch", "-n", "-i", "500", "-f", "{title}", timeout=3)
            lines = watch.stdout
        except subprocess.TimeoutExpired as e:
            lines = (e.stdout or b"").decode() if isinstance(e.stdout, bytes) else (e.stdout or "")
        if TITLE not in lines.splitlines():
            raise Fail(f"watch: no line for the test window: {lines!r}")
        print("ok   watch")

        if self.python:
            self.check_python(want)

        # Last: it opens a second window, which takes the focus.
        if self.desktop == "kde":
            self.check_kde_fallback(want)

    def check_kde_fallback(self, want: str) -> None:
        """KWin D-Bus scripting: what a program without the .desktop grant
        uses. With no Wayland socket and -b kde, wininfo can only use it."""
        env = {k: v for k, v in self.env.items() if k != "WAYLAND_DISPLAY"}
        cmd = [str(self.wininfo), "-b", "kde"]
        out = subprocess.run([*cmd, "-n", "-f", "{backend}|{app_id}|{title}"], env=env,
                             capture_output=True, text=True, timeout=10)
        got = out.stdout.strip()
        if got != want:
            raise Fail(f"kde fallback active: expected {want!r}, got {got!r} {out.stderr.strip()!r}")
        print(f"ok   kde fallback: {got}")

        # With a 60 s check interval, only KWin's report can wake watch in time.
        watch = subprocess.Popen([*cmd, "watch", "-n", "-i", "60000", "-f", "{title}"], env=env,
                                 stdout=subprocess.PIPE, stderr=self.log, text=True, start_new_session=True)
        try:
            first = self.read_line(watch, 10)
            if first != TITLE:
                raise Fail(f"kde fallback watch: expected {TITLE!r} first, got {first!r}")
            opened = time.monotonic()
            self.spawn("foot", "--app-id", APP_ID, "--title", SECOND_TITLE, "sleep", "600")
            seen = []
            while time.monotonic() - opened < 10:
                line = self.read_line(watch, opened + 10 - time.monotonic())
                if line is None:
                    break
                seen.append(line)
                if line == SECOND_TITLE:
                    print(f"ok   kde fallback watch: woke {time.monotonic() - opened:.1f}s after a new window")
                    return
            raise Fail(f"kde fallback watch: no line for the new window within 10 s: {seen!r}")
        finally:
            watch.terminate()
            watch.wait(5)

    @staticmethod
    def read_line(proc: subprocess.Popen, seconds: float) -> str | None:
        """One line of proc's output, or None after `seconds`."""
        ready, _, _ = select.select([proc.stdout], [], [], max(seconds, 0))
        if not ready:
            return None
        line = proc.stdout.readline()
        return line.rstrip("\n") if line else None

    def check_python(self, want: str) -> None:
        code = (
            "import wininfo\n"
            "w = wininfo.Wininfo().active()\n"
            "fg = w and w.foreground()\n"
            "print(f'{w.backend}|{w.app_id}|{w.title}' if w else 'None')\n"
            "print(fg.name if fg else '')\n"
        )
        out = self.run(str(self.python), "-c", code).stdout.splitlines()
        got = out[0] if out else ""
        if got != want:
            raise Fail(f"python active: expected {want!r}, got {got!r}")
        if self.has_pid and (len(out) < 2 or out[1] != "sleep"):
            raise Fail(f"python foreground: expected 'sleep', got {out[1:]!r}")
        print(f"ok   python: {got}")

    def close(self) -> None:
        for proc in reversed(self.procs):
            self.signal(proc, signal.SIGTERM)
        for proc in self.procs:
            try:
                proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                self.signal(proc, signal.SIGKILL)
        self.procs.clear()
        self.log.close()

    @staticmethod
    def signal(proc: subprocess.Popen, sig: int) -> None:
        try:
            os.killpg(proc.pid, sig)
        except ProcessLookupError:
            pass

    def log_tail(self, lines: int = 40) -> str:
        text = (self.runtime / "desktop.log").read_text(errors="replace")
        return "\n".join(text.splitlines()[-lines:])


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("desktop", choices=["kde", "sway", "labwc", "gnome", "x11"])
    parser.add_argument("--wininfo", default="target/release/wininfo", type=Path)
    parser.add_argument("--python", type=Path, help="a Python that can import wininfo")
    args = parser.parse_args()
    wininfo = args.wininfo.resolve()
    if not wininfo.exists():
        print(f"no wininfo at {wininfo}; build first", file=sys.stderr)
        return 2

    session = Session(args.desktop, wininfo, args.python)
    try:
        session.start()
        session.check()
        print(f"PASS ({args.desktop})")
        return 0
    except Fail as e:
        session.close()
        print(f"FAIL ({args.desktop}): {e}\n--- desktop log ---\n{session.log_tail()}", file=sys.stderr)
        return 1
    finally:
        session.close()
        shutil.rmtree(session.runtime, ignore_errors=True)


if __name__ == "__main__":
    sys.exit(main())
