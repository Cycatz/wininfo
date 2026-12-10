// `free_unix`: Unix desktops that are not Apple's (Linux, FreeBSD,
// OpenBSD, NetBSD, DragonFly), where windows come from Wayland
// compositors, GNOME, or X11.
fn main() {
    println!("cargo::rustc-check-cfg=cfg(free_unix)");
    println!("cargo::rustc-check-cfg=cfg(free_bsd)");
    println!("cargo::rustc-check-cfg=cfg(has_platform)");
    let os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let family = std::env::var("CARGO_CFG_TARGET_FAMILY").unwrap_or_default();
    let vendor = std::env::var("CARGO_CFG_TARGET_VENDOR").unwrap_or_default();
    if family.split(',').any(|f| f == "unix") && vendor != "apple" && os != "android" {
        println!("cargo::rustc-cfg=free_unix");
        println!("cargo::rustc-cfg=has_platform");
    }
    // Systems with a window backend and a process table.
    if os == "macos" || os == "windows" {
        println!("cargo::rustc-cfg=has_platform");
    }
    // The BSDs (not Apple's): process facts through sysctl.
    if ["freebsd", "dragonfly", "netbsd", "openbsd"].contains(&os.as_str()) {
        println!("cargo::rustc-cfg=free_bsd");
    }
}
