fn main() {
    // Embed the Windows application manifest into every PE this crate links:
    // the app binary and, critically, the `cargo test` executables.
    //
    // tauri-build's default path bakes the manifest into a compiled resource
    // that embed-resource attaches to bin targets only, so the test binaries
    // start with no manifest at all. An unmanifested process resolves
    // `comctl32.dll` to the legacy 5.82 copy in System32, which does not
    // export by name the Common Controls v6 entry points the Tauri window
    // stack imports at load time (`SetWindowSubclass`, `TaskDialogIndirect`,
    // ...), so the loader kills the process with STATUS_ENTRYPOINT_NOT_FOUND
    // before a single test runs. Routing the manifest through the linker
    // instead covers the bin, cdylib, unit-test, and integration-test links
    // uniformly; the resource-embedded copy is disabled below so the app
    // binary does not carry a duplicate RT_MANIFEST. Tauri wires its own
    // workspace test binaries the same way (tauri-apps/tauri#4383).
    let target_os = std::env::var("CARGO_CFG_TARGET_OS");
    let target_env = std::env::var("CARGO_CFG_TARGET_ENV");
    if target_os.as_deref() == Ok("windows") && target_env.as_deref() == Ok("msvc") {
        let manifest = std::env::current_dir()
            .expect("build script has no working directory")
            .join("windows-app-manifest.xml");
        println!("cargo:rerun-if-changed={}", manifest.display());
        println!("cargo:rustc-link-arg=/MANIFEST:EMBED");
        println!("cargo:rustc-link-arg=/MANIFESTINPUT:{}", manifest.display());
    }

    tauri_build::try_build(
        tauri_build::Attributes::new()
            .windows_attributes(tauri_build::WindowsAttributes::new_without_app_manifest()),
    )
    .expect("failed to run tauri-build");
}
