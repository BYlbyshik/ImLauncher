fn main() {
    slint_build::compile("ui/app.slint").expect("failed to compile Slint UI");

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
