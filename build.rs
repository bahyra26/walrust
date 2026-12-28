fn main() {
    look_up_late();
    // Texts are found by themselves, not by where they stand: Rust uses the same files.
    let config = slint_build::CompilerConfiguration::new()
        .with_style("fluent".into())
        .with_bundled_translations("lang")
        .with_default_translation_context(slint_build::DefaultTranslationContext::None);
    slint_build::compile_with_config("ui/app.slint", config).expect("UI should compile");
    // The icon and the names that Windows shows are part of the exe; Linux has none.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    println!("cargo:rerun-if-changed=assets/app.ico");
    let mut resource = winresource::WindowsResource::new();
    resource
        .set_icon("assets/app.ico")
        .set("ProductName", "Walrust")
        // Complete, so that Windows and virus scanners can tell what this is.
        .set("FileDescription", "Walrust, an unofficial WhatsApp client")
        .set("CompanyName", "Walrust (open source)")
        .set("LegalCopyright", "GPL-3.0, github.com/bahyra26/walrust")
        .set("InternalName", "walrust")
        .set("OriginalFilename", "walrust.exe");
    resource.compile().expect("icon should be added to the exe");
}

/// What Windows 7 does not have is only looked for when it is used: see `src/older.rs`.
fn look_up_late() {
    if std::env::var("CARGO_CFG_TARGET_VENDOR").as_deref() != Ok("win7") {
        return;
    }
    for library in [
        "combase.dll",
        "api-ms-win-core-winrt-l1-1-0.dll",
        "api-ms-win-core-winrt-error-l1-1-0.dll",
        "d3d11.dll",
    ] {
        println!("cargo:rustc-link-arg=/DELAYLOAD:{library}");
    }
    println!("cargo:rustc-link-arg=delayimp.lib");
}
