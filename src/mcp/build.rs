//! A sandboxed command-line tool takes the identity of its container from an
//! Info.plist in its executable, so the helper's goes into `__TEXT,__info_plist`.
fn main() {
    println!("cargo::rerun-if-changed=Info.plist");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos") {
        return;
    }
    let plist = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("Info.plist");
    println!(
        "cargo::rustc-link-arg-bin=thufur-mcp=-Wl,-sectcreate,__TEXT,__info_plist,{}",
        plist.display()
    );
}
