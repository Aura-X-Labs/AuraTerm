fn main() {
    // Refresh the About dialog timestamp when the app's sources change.
    println!("cargo:rerun-if-changed=src");
    println!("cargo:rerun-if-changed=../crates/session-core/src");
    println!("cargo:rerun-if-changed=../src");
    let build_time = chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
    println!("cargo:rustc-env=BUILD_TIME={}", build_time);

    tauri_build::build()
}
