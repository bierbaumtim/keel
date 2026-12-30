fn main() -> Result<(), String> {
    // build.rs runs on the host; only a Windows host has the resource compiler winresource needs.
    #[cfg(windows)]
    if std::env::var_os("CARGO_CFG_WINDOWS").is_some() {
        println!("cargo::rerun-if-changed=Cargo.toml");
        println!("cargo::rerun-if-changed=../../assets/keel.ico");
        // Version strings come from `[package.metadata.winresource]` and the package version.
        winresource::WindowsResource::new()
            // GPUI loads the window and taskbar icon by the ID 1.
            .set_icon_with_id("../../assets/keel.ico", "1")
            .compile()
            .map_err(|error| {
                format!("the Windows resource compiler must embed the icon and version information: {error}")
            })?;
    }
    Ok(())
}
