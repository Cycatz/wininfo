#!/usr/bin/env python3
"""Builds the C API and installs it: libwininfo.so, libwininfo.a,
wininfo.h, and wininfo.pc.

    python3 tools/install_capi.py --prefix ~/.local
"""

import argparse
import shutil
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent


def native_libs():
    """The system libraries a program linking libwininfo.a needs too."""
    out = subprocess.run(
        ["cargo", "rustc", "--release", "-p", "wininfo-capi", "--crate-type", "staticlib",
         "--", "--print", "native-static-libs"],
        cwd=ROOT, capture_output=True, text=True, check=True,
    ).stderr
    for line in out.splitlines():
        if "native-static-libs:" in line:
            return line.split("native-static-libs:", 1)[1].strip()
    return ""


def install(src, dest):
    """Copies src to dest; replaces a link at dest instead of following it."""
    if dest.is_symlink():
        dest.unlink()
    shutil.copy2(src, dest)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--prefix", default=str(Path.home() / ".local"))
    parser.add_argument("--libdir", help="default: PREFIX/lib64 if it exists, else PREFIX/lib")
    args = parser.parse_args()

    prefix = Path(args.prefix).expanduser()
    libdir = Path(args.libdir) if args.libdir else (
        prefix / "lib64" if (prefix / "lib64").is_dir() else prefix / "lib")
    subprocess.run(["cargo", "build", "--release", "-p", "wininfo-capi"], cwd=ROOT, check=True)
    private = native_libs()
    version = next(line.split('"')[1] for line in (ROOT / "Cargo.toml").read_text().splitlines()
                   if line.startswith("version"))

    built = ROOT / "target" / "release"
    (prefix / "include").mkdir(parents=True, exist_ok=True)
    (libdir / "pkgconfig").mkdir(parents=True, exist_ok=True)
    install(ROOT / "crates/wininfo-capi/include/wininfo.h", prefix / "include" / "wininfo.h")
    if (built / "libwininfo.a").exists():
        install(built / "libwininfo.a", libdir / "libwininfo.a")
    if (built / "libwininfo.so").exists():
        # libwininfo.so.X.Y.Z, then the SONAME link programs load at run
        # time, then the plain name the linker uses (see the C API's build.rs).
        major, minor, _ = version.split(".", 2)
        soname = f"libwininfo.so.0.{minor}" if major == "0" else f"libwininfo.so.{major}"
        real = f"libwininfo.so.{version}"
        install(built / "libwininfo.so", libdir / real)
        for link, target in ((soname, real), ("libwininfo.so", soname)):
            if (libdir / link).is_symlink() or (libdir / link).exists():
                (libdir / link).unlink()
            (libdir / link).symlink_to(target)
    (libdir / "pkgconfig" / "wininfo.pc").write_text(f"""prefix={prefix}
libdir={libdir}
includedir=${{prefix}}/include

Name: wininfo
Description: Which window is active, on any desktop
Version: {version}
Libs: -L${{libdir}} -lwininfo
Libs.private: {private}
Cflags: -I${{includedir}}
""")
    print(f"installed to {prefix} (libraries in {libdir})")
    print(f"static linking also needs: {private}")


if __name__ == "__main__":
    sys.exit(main())
