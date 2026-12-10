#!/usr/bin/env python3
"""Builds tests/capi_test.c against the static C library and runs it."""

import shlex
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "tools"))
from install_capi import native_libs  # noqa: E402


def main():
    subprocess.run(["cargo", "build", "--release", "-p", "wininfo-capi"], cwd=ROOT, check=True)
    out = ROOT / "target" / "capi_test"
    subprocess.run(
        ["cc", "-Wall", "-Werror", "-o", str(out), str(ROOT / "tests/capi_test.c"),
         "-I", str(ROOT / "crates/wininfo-capi/include"),
         str(ROOT / "target/release/libwininfo.a"), *shlex.split(native_libs())],
        check=True,
    )
    sys.exit(subprocess.run([str(out)]).returncode)


if __name__ == "__main__":
    main()
