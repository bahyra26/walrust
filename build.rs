fn main() {
    // Texts are found by themselves, not by where they stand: Rust uses the same files.
    let config = slint_build::CompilerConfiguration::new()
        .with_style("fluent".into())
        .with_bundled_translations("lang")
        .with_default_translation_context(slint_build::DefaultTranslationContext::None);
    slint_build::compile_with_config("ui/app.slint", config).expect("UI should compile");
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
