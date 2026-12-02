fn main() {
    let config = slint_build::CompilerConfiguration::new()
        .with_default_translation_context(slint_build::DefaultTranslationContext::None)
        .with_bundled_translations("ui/lang");
    slint_build::compile_with_config("ui/app.slint", config).expect("failed to compile Slint UI");
    println!("cargo:rerun-if-changed=ui/lang/ru/LC_MESSAGES/imlauncher.po");

    #[cfg(windows)]
    {
        // Link the Windows icon/version resource directly as a .res object.
        // This avoids winres generating a synthetic resource.lib, which caused
        // rustc/link to terminate with STATUS_ACCESS_VIOLATION on MSVC builds.
        let _ = embed_resource::compile("assets/imlauncher.rc", embed_resource::NONE);
    }

    println!("cargo:rerun-if-changed=assets/imlauncher.rc");
    println!("cargo:rerun-if-changed=assets/imlauncher.ico");
    println!("cargo:rerun-if-changed=assets/imlauncher.png");
}
