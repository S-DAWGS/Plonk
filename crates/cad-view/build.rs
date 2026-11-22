fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        println!("cargo:rerun-if-changed=src/mac_menu.m");
        cc::Build::new()
            .file("src/mac_menu.m")
            .flag("-fobjc-arc")
            .compile("cascade_appkit");
        println!("cargo:rustc-link-lib=framework=AppKit");
    }
}
