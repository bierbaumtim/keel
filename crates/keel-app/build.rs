fn main() {
    println!("cargo::rerun-if-changed=keel.rc");
    println!("cargo::rerun-if-changed=../../assets/keel.ico");
    // Into the program itself: the window and the taskbar take the icon from there.
    if std::env::var_os("CARGO_CFG_WINDOWS").is_some() {
        embed_resource::compile("keel.rc", embed_resource::NONE)
            .manifest_optional()
            .unwrap();
    }
}
