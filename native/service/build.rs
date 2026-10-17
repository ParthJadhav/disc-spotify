fn main() {
    println!("cargo:rerun-if-changed=src/fp_mode.c");
    if std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() == Ok("mips")
        && std::env::var("CARGO_CFG_TARGET_FEATURE").unwrap_or_default().split(',').any(|f| f == "fp64") {
        cc::Build::new().file("src/fp_mode.c").compile("disc_fp_mode");
    }
}
