// Gives the shared library a versioned SONAME on ELF systems (Linux and
// the BSDs), so a program built against one ABI never loads another:
// libwininfo.so.0.4 for 0.4.x (before 1.0 each minor release may change
// the ABI), libwininfo.so.1 for 1.x. tools/install_capi.py makes the
// matching links.
fn main() {
    let os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if ["macos", "ios", "windows", "android"].contains(&os.as_str()) {
        return;
    }
    let major = env!("CARGO_PKG_VERSION_MAJOR");
    let minor = env!("CARGO_PKG_VERSION_MINOR");
    let soname = if major == "0" { format!("libwininfo.so.0.{minor}") } else { format!("libwininfo.so.{major}") };
    println!("cargo::rustc-cdylib-link-arg=-Wl,-soname,{soname}");
}
