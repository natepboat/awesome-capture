//! Gives the Windows programs their icon.

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-changed=packaging/icons/icon.ico");
    #[cfg(windows)]
    if std::env::var("CARGO_CFG_TARGET_OS").is_ok_and(|system| system == "windows")
        && let Err(problem) = winresource::WindowsResource::new()
            .set_icon("packaging/icons/icon.ico")
            .compile()
    {
        panic!("Could not add the icon: {problem}");
    }
}
