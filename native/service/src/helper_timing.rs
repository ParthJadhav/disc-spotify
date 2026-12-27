//! Optional, numeric-only helper lifecycle diagnostics. No packet contents or clock origins.
#[derive(Clone, Copy, Default, serde::Serialize, serde::Deserialize)]
pub(crate) struct SenderTiming {
    pub packets: u64,
    pub span_us: u64,
    pub max_gap_us: u64,
    /// One-based index of the packet ending the largest gap. Zero if absent.
    #[serde(default)]
    pub max_gap_packet: u64,
    /// Interval before STOP's partial packet, if there was one.
    #[serde(default)]
    pub padded_stop_gap_us: u64,
    pub under_1_ms: u64,
    pub over_30_ms: u64,
    pub over_100_ms: u64,
    #[serde(default)]
    pub keepalives: u32,
    #[serde(default)]
    pub max_keepalive_us: u64,
    /// Numeric control error of the failed keepalive, if any.
    #[serde(default)]
    pub keepalive_error: u8,
    /// Gap ending at the first submitted packet after a keepalive.
    #[serde(default)]
    pub max_after_keepalive_us: u64,
}

pub(crate) fn enabled() -> bool {
    std::env::var_os("DISC_PLAYBACK_DIAGNOSTIC").as_deref() == Some(std::ffi::OsStr::new("1"))
}
