fn main() {
    println!("cargo:rustc-check-cfg=cfg(native_services)");
    println!("cargo:rustc-cfg=native_services");
}
