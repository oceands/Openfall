fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        println!("cargo:rerun-if-changed=src/driver/macos/sck_capture.m");
        let out_dir = std::path::PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR missing"));
        let obj = out_dir.join("sck_capture.o");
        let lib = out_dir.join("libopenfall_sck.a");

        let status = std::process::Command::new("clang")
            .args([
                "-c",
                "-fobjc-arc",
                "-O2",
                "-fPIC",
                "src/driver/macos/sck_capture.m",
                "-o",
            ])
            .arg(&obj)
            .status()
            .expect("failed to invoke clang for macOS ScreenCaptureKit shim");
        assert!(status.success(), "clang failed compiling sck_capture.m");

        let ar_status = std::process::Command::new("ar")
            .arg("rcs")
            .arg(&lib)
            .arg(&obj)
            .status()
            .expect("failed to archive libopenfall_sck.a");
        assert!(ar_status.success(), "ar failed archiving libopenfall_sck.a");

        println!("cargo:rustc-link-search=native={}", out_dir.display());
        println!("cargo:rustc-link-lib=static=openfall_sck");
        println!("cargo:rustc-link-lib=framework=ScreenCaptureKit");
        println!("cargo:rustc-link-lib=framework=CoreGraphics");
        println!("cargo:rustc-link-lib=framework=CoreFoundation");
        println!("cargo:rustc-link-lib=framework=Foundation");
    }
    tauri_build::build()
}
