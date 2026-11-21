fn main() {
    #[cfg(feature = "occt-probe")]
    {
        // opencascade-sys already runs occt_sys::build_occt() into this same directory.
        // Calling it here too ran two CMake builds of one tree at once. Cargo gives no
        // ordering between the two build scripts, so build OCCT first with
        // `cargo build --release -p occt-prebuild` (run.py does this).
        let root = occt_sys::occt_path();
        let include = ["include/opencascade", "include", "inc"]
            .iter()
            .map(|path| root.join(path))
            .find(|path| path.join("TopoDS_Shape.hxx").is_file())
            .unwrap_or_else(|| {
                panic!(
                    "OCCT headers not found under {}. Build OCCT first: \
                     cargo build --release --locked -p occt-prebuild",
                    root.display()
                )
            });
        cxx_build::bridge("src/bin/occt.rs")
            .file("native/query.cpp")
            .include("native")
            .include(include)
            .std("c++17")
            .compile("kernel-probe-query");
        for file in ["native/query.hpp", "native/query.cpp", "src/bin/occt.rs"] {
            println!("cargo:rerun-if-changed={file}");
        }
    }
}
