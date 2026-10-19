fn main() {
    println!("cargo:rerun-if-env-changed=SOURCE_DATE_EPOCH");
    let epoch=std::env::var("SOURCE_DATE_EPOCH").ok().and_then(|s|s.parse::<u64>().ok()).unwrap_or(1_735_689_600);
    println!("cargo:rustc-env=DISC_BUILD_EPOCH={epoch}");
    println!("cargo:rerun-if-changed=src/fp_mode.c");
    if std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() == Ok("mips")
        && std::env::var("CARGO_CFG_TARGET_FEATURE").unwrap_or_default().split(',').any(|f| f == "fp64") {
        cc::Build::new().file("src/fp_mode.c").compile("disc_fp_mode");
    }
}
