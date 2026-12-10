# wininfo

wininfo is a cross-platform library and CLI for querying the active
window and its foreground process on Linux (Wayland and X11), the BSDs,
macOS, and Windows. Available as a Rust crate (`wininfo`), a CLI
(`wininfo-cli`), a C library (`libwininfo`), a Python module
(`pywininfo`), and a JavaScript addon (`@cycatz/wininfo`).

## Commands

- Run the checks: `python3 tools/check.py` (doc rules and `cargo test --locked`)
- Lint: `cargo clippy --locked --all-targets -- -D warnings`
- Build: `cargo build --release` (`libwayland-client` is loaded at runtime via `dlopen`, so no C libraries are needed to build)
- Install the C library: `python3 tools/install_capi.py --prefix ~/.local`
- C API and Node tests: `python3 tests/capi_test.py`, `cargo build -p wininfo-node && node tests/node_test.js`
- Desktop tests: `tests/session_test.py DESKTOP` (kde, sway, labwc, gnome,
  x11) starts a headless session and checks what wininfo reports. CI runs
  these and the BSD, macOS, and Windows jobs in `.github/workflows/ci.yml`.
- Releases: pushing a `v*` tag triggers `.github/workflows/release.yml`
  (PyPI `pywininfo`), `.github/workflows/release-node.yml` (npm
  `@cycatz/wininfo`), and `.github/workflows/release-crates.yml`
  (crates.io `wininfo`, then `wininfo-cli`). All three use trusted
  publishing, so no tokens are stored.
- AUR: `packaging/aur/PKGBUILD` builds the `wininfo` (CLI and C library) and
  `python-wininfo` packages from the release tarball. After a release, bump
  `pkgver`, reset `pkgrel=1`, update `sha256sums`, regenerate `.SRCINFO`
  (`makepkg --printsrcinfo > .SRCINFO`), and copy both into the AUR repo.

## Layout

| Path | What it is |
|---|---|
| `crates/wininfo/` | The Rust crate: backends per desktop (including KWin D-Bus fallback), and the process part |
| `crates/wininfo-cli/` | The `wininfo` command (`wininfo-cli` on crates.io) |
| `crates/wininfo-capi/` | The C API (`libwininfo`) and `include/wininfo.h` |
| `crates/wininfo-python/` | The Python module (`pywininfo` on PyPI, `import wininfo`) |
| `crates/wininfo-node/` | The JavaScript addon (`@cycatz/wininfo` on npm), with TypeScript types |
| `data/` | Optional KDE `.desktop` file for direct Wayland window events |
| `tests/` | Desktop, native, C API, and Node tests |
| `tools/` | The C library installer and the check script |

