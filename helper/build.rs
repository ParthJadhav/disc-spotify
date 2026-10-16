fn main() {
    let mut c = cc::Build::new();
    c.no_default_flags(true).include("c").flag("-std=c11").flag("-O2")
        .flag("-Wall").flag("-Wextra").flag("-Werror").flag("-fno-short-enums");
    for unit in ["alac352", "alac_tail", "pcm_packetizer", "rtp_audio", "rtsp_parser", "transport_value"] {
        c.file(format!("c/{unit}.c"));
    }
    println!("cargo:rerun-if-changed=c");
    c.compile("disc_airplay_native_decoder_join_sim_v2");
    if std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() == Ok("mips") {
        cc::Build::new().no_default_flags(true).include("c").flag("-std=c11")
            .flag("-O2").flag("-fno-short-enums").file("c/bridge-mips-abi-v1.c")
            .compile("disc_airplay_abi_witness");
    }
}
