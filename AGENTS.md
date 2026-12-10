# wininfo

Which window is active, on any desktop: Linux, the BSDs, macOS, and
Windows. A Rust crate, with a C library (libwininfo), a Python module, a
JavaScript addon, and a command.

## Commands

- Run the checks: `python3 tools/check.py` (doc rules and `cargo test --locked`)
- Build: `cargo build --release` (needs libwayland-client through pkg-config
  on Linux and the BSDs)
- Install the C library: `python3 tools/install_capi.py --prefix ~/.local`
- Desktop tests: `tests/session_test.py DESKTOP` (kde, sway, labwc, gnome,
  x11) starts a headless session and checks what wininfo reports. CI runs
  these and the BSD, macOS, and Windows jobs in `.github/workflows/ci.yml`.

## Layout

| Path | What it is |
|---|---|
| `crates/wininfo/` | The Rust crate: backends per desktop, and the process part |
| `crates/wininfo-cli/` | The `wininfo` command |
| `crates/wininfo-capi/` | The C API (libwininfo) and `include/wininfo.h` |
| `crates/wininfo-python/` | The Python module |
| `crates/wininfo-node/` | The JavaScript addon, with TypeScript types |
| `data/` | The KDE `.desktop` file that grants window access |
| `tests/` | Desktop, native, C API, and Node tests |
| `tools/` | The C library installer and the check script |

