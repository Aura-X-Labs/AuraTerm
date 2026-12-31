fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        // A standalone Cargo binary has no .app/Contents/Info.plist. AppKit
        // gets its menu bar name from the executable's embedded plist instead.
        let plist = "scripts/desktop/standalone.plist";
        println!("cargo:rerun-if-changed={plist}");
        println!("cargo:rustc-link-arg-bin=auraterm=-Wl,-sectcreate,__TEXT,__info_plist,{plist}");
    }
}
