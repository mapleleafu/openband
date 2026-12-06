fn main() {
    #[cfg(target_os = "macos")]
    {
        println!("cargo:rerun-if-changed=native/macos_bridge.m");
        let out_dir = std::env::var("OUT_DIR").expect("OUT_DIR");
        let obj = format!("{out_dir}/macos_bridge.o");
        let lib = format!("{out_dir}/libmacos_bridge.a");

        let status = std::process::Command::new("clang")
            .args([
                "-O2",
                "-fobjc-arc",
                "-c",
                "native/macos_bridge.m",
                "-o",
                &obj,
            ])
            .status()
            .expect("failed to invoke clang");
        assert!(status.success(), "clang failed compiling macos_bridge.m");

        let status = std::process::Command::new("ar")
            .args(["rcs", &lib, &obj])
            .status()
            .expect("failed to invoke ar");
        assert!(status.success(), "ar failed archiving libmacos_bridge.a");

        println!("cargo:rustc-link-search=native={out_dir}");
        println!("cargo:rustc-link-lib=static=macos_bridge");
        println!("cargo:rustc-link-lib=framework=Foundation");
        println!("cargo:rustc-link-lib=framework=IOBluetooth");
        println!("cargo:rustc-link-lib=framework=CoreAudio");
        println!("cargo:rustc-link-lib=framework=CoreFoundation");
    }
}
