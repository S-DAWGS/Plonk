//! Builds the bundled Open CASCADE once and compiles the C++ side of the adapter.
//!
//! This crate is the only package in the workspace that calls `occt_sys::build_occt()`.
//! The kernel probe found that two build scripts building OCCT into the same
//! `target/OCCT` directory at the same time corrupt each other, and Cargo gives no
//! ordering between unrelated build scripts. Keeping one caller avoids that race.

/// Toolkits used by native/occt.cpp: primitives, Boolean cut, topology, mass
/// properties and meshing.
const OCCT_LIBS: &[&str] = &[
    "TKDESTEP",
    "TKXSBase",
    "TKDE",
    "TKOffset",
    "TKFeat",
    "TKFillet",
    "TKBool",
    "TKBO",
    "TKMesh",
    "TKPrim",
    "TKShHealing",
    "TKTopAlgo",
    "TKGeomAlgo",
    "TKBRep",
    "TKGeomBase",
    "TKG3d",
    "TKG2d",
    "TKMath",
    "TKernel",
];

fn main() {
    println!("cargo:rerun-if-env-changed=PLONK_OCCT_ROOT");
    // A previously built static OCCT installation can be reused across worktrees.
    let root = if let Some(path) = std::env::var_os("PLONK_OCCT_ROOT") {
        let root = std::path::PathBuf::from(path);
        assert!(root.join("lib/libTKernel.a").is_file(), "PLONK_OCCT_ROOT needs static OCCT libraries");
        root
    } else {
        occt_sys::build_occt();
        occt_sys::occt_path()
    };
    // occt-sys installs headers straight into include/. Other OCCT installs use
    // include/opencascade or inc/. Same search as probes/kernel-probe/build.rs.
    let include = ["include/opencascade", "include", "inc"]
        .iter()
        .map(|path| root.join(path))
        .find(|path| path.join("TopoDS_Shape.hxx").is_file())
        .unwrap_or_else(|| panic!("OCCT headers not found under {}", root.display()));

    cxx_build::bridge("src/ffi.rs")
        .file("native/occt.cpp")
        .include("native")
        .include(&include)
        .std("c++17")
        // OCCT's own NCollection_UBTreeFiller.hxx calls sprintf.
        .flag_if_supported("-Wno-deprecated-declarations")
        .compile("cad-occt-native");

    println!(
        "cargo:rustc-link-search=native={}",
        root.join("lib").display()
    );
    // Core toolkits first: static objects are built in link order and destroyed in
    // reverse, so OCCT's type registry must exist before the STEP tables that
    // release types into it at exit.
    for lib in OCCT_LIBS.iter().rev() {
        println!("cargo:rustc-link-lib=static={lib}");
    }
    for file in [
        "src/ffi.rs",
        "native/occt.hpp",
        "native/occt.cpp",
        "native/thread.hxx",
    ] {
        println!("cargo:rerun-if-changed={file}");
    }
}
