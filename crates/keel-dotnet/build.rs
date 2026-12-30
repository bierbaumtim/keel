fn main() -> Result<(), String> {
    // build.rs runs on the host; only a Windows host has the resource compiler winresource needs.
    #[cfg(windows)]
    if std::env::var_os("CARGO_CFG_WINDOWS").is_some() {
        println!("cargo::rerun-if-changed=Cargo.toml");
        // Version strings come from `[package.metadata.winresource]` and the package version.
        winresource::WindowsResource::new()
            .compile()
            .map_err(|error| {
                format!("the Windows resource compiler must embed the version information: {error}")
            })?;
    }
    Ok(())
}
