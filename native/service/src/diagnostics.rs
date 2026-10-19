//! Fixed public diagnostics; error strings and credentials never cross IPC.
use std::{sync::OnceLock, time::{Duration, Instant, SystemTime, UNIX_EPOCH}};
#[derive(Clone, Copy, Debug, Default, PartialEq, serde::Serialize)]
#[serde(rename_all="snake_case")]
pub(crate) enum RecoveryReason {
    NoNetwork, Clock, Dns, Unreachable, RateLimited, ServerError, SessionLost,
    #[default]
    Unknown,
}
static START:OnceLock<Instant>=OnceLock::new();
pub(crate) fn process_uptime_ms()->u64 {START.get_or_init(Instant::now).elapsed().as_millis().min(u64::MAX as u128) as u64}
pub(crate) fn clock_untrusted()->bool {
    let floor=env!("DISC_BUILD_EPOCH").parse::<u64>().unwrap_or(1_735_689_600);
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or(Duration::ZERO).as_secs()<floor
}
