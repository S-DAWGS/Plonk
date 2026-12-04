fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        println!("cargo:rerun-if-changed=src/mac_menu.m");
        println!("cargo:rerun-if-changed=src/memory_macos.c");
        cc::Build::new()
            .file("src/memory_macos.c")
            .compile("plonk_memory");
        cc::Build::new()
            .file("src/mac_menu.m")
            .flag("-fobjc-arc")
            .compile("cascade_appkit");
        println!("cargo:rustc-link-lib=framework=AppKit");
    }
}
