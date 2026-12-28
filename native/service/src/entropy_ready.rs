//! Bounded Linux RNG-initialization admission, not an entropy-quality certificate.
//! No device fallback, OpenSSL/rand initialization, storage, or byte publication.
use std::time::{Duration, Instant};

const MAX_WAIT: Duration = Duration::from_secs(60);
const BACKOFF: Duration = Duration::from_millis(20);
const MAX_BACKOFF: Duration = Duration::from_millis(250);

/// Only the real nonblocking syscall path can return this startup permit.
/// It is deliberately neither constructible outside this module nor clonable.
#[derive(Debug)]
pub(crate) struct Ready {
    _private: (),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WaitError {
    Cancelled,
    TimedOut,
    Unavailable,
    PermanentFailure,
    ZeroRead,
    ShortRead,
    ClockFault,
    InvalidBudget,
    #[cfg(any(not(target_os = "linux"), test, feature = "qualification"))]
    UnsupportedPlatform,
}

/// Public-to-the-crate only for explicitly guarded deterministic fixtures.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ProbeOutcome {
    FullRead,
    WouldBlock,
    Interrupted,
    Unavailable,
    PermanentFailure,
    ZeroRead,
    ShortRead,
}

pub(crate) fn wait(cancelled: impl FnMut() -> bool) -> Result<Ready, WaitError> {
    wait_for(MAX_WAIT, cancelled)
}

/// The real VM probe may choose a smaller budget; callers cannot extend sixty seconds.
pub(crate) fn wait_for(
    budget: Duration,
    cancelled: impl FnMut() -> bool,
) -> Result<Ready, WaitError> {
    wait_for_observed(budget, cancelled, |_| {})
}

/// Real-syscall observations only; the observer receives no random bytes or permit.
pub(crate) fn wait_for_observed(
    budget: Duration,
    mut cancelled: impl FnMut() -> bool,
    mut observe: impl FnMut(ProbeOutcome),
) -> Result<Ready, WaitError> {
    if budget.is_zero() || budget > MAX_WAIT {
        return Err(WaitError::InvalidBudget);
    }
    if cancelled() {
        return Err(WaitError::Cancelled);
    }
    #[cfg(not(target_os = "linux"))]
    {
        return Err(WaitError::UnsupportedPlatform);
    }
    #[cfg(target_os = "linux")]
    {
        let start = Instant::now();
        wait_core(
            budget,
            || {
                let outcome = probe();
                observe(outcome);
                outcome
            },
            || Instant::now().checked_duration_since(start).ok_or(WaitError::ClockFault),
            &mut cancelled,
            std::thread::sleep,
        )?;
        // The shared core performs final admission against its last clock sample.
        Ok(Ready { _private: () })
    }
}

/// Exercises the identical wait policy but cannot return or manufacture a Ready permit.
/// The caller must establish its fixture-only guard before supplying simulated outcomes.
#[cfg(any(test, feature = "qualification"))]
pub(crate) fn fixture_wait(
    budget: Duration,
    probe: impl FnMut() -> ProbeOutcome,
    mut now: impl FnMut() -> Duration,
    cancelled: impl FnMut() -> bool,
    pause: impl FnMut(Duration),
) -> Result<(), WaitError> {
    wait_core(budget, probe, || Ok(now()), cancelled, pause)
}

fn wait_core(
    budget: Duration,
    mut probe: impl FnMut() -> ProbeOutcome,
    mut now: impl FnMut() -> Result<Duration, WaitError>,
    mut cancelled: impl FnMut() -> bool,
    mut pause: impl FnMut(Duration),
) -> Result<(), WaitError> {
    if budget.is_zero() || budget > MAX_WAIT {
        return Err(WaitError::InvalidBudget);
    }
    let start = now()?;
    let mut previous = start;
    let mut backoff = BACKOFF;
    loop {
        if cancelled() {
            return Err(WaitError::Cancelled);
        }
        let before = now()?;
        if cancelled() {
            return Err(WaitError::Cancelled);
        }
        if before < previous {
            return Err(WaitError::ClockFault);
        }
        previous = before;
        if before - start >= budget {
            return Err(WaitError::TimedOut);
        }
        let outcome = probe();
        if cancelled() {
            return Err(WaitError::Cancelled);
        }
        let after = now()?;
        if cancelled() {
            return Err(WaitError::Cancelled);
        }
        if after < previous {
            return Err(WaitError::ClockFault);
        }
        previous = after;
        let elapsed = after - start;
        if elapsed >= budget {
            return Err(WaitError::TimedOut);
        }
        match outcome {
            ProbeOutcome::FullRead => {
                if cancelled() {
                    return Err(WaitError::Cancelled);
                }
                // Retain the post-probe sample: a final regression can remain
                // later than the origin and must still refuse admission.
                let final_sample = now()?;
                if cancelled() {
                    return Err(WaitError::Cancelled);
                }
                if final_sample < previous {
                    return Err(WaitError::ClockFault);
                }
                if final_sample - start >= budget {
                    return Err(WaitError::TimedOut);
                }
                return Ok(());
            }
            ProbeOutcome::Unavailable => return Err(WaitError::Unavailable),
            ProbeOutcome::PermanentFailure => return Err(WaitError::PermanentFailure),
            ProbeOutcome::ZeroRead => return Err(WaitError::ZeroRead),
            ProbeOutcome::ShortRead => return Err(WaitError::ShortRead),
            ProbeOutcome::WouldBlock | ProbeOutcome::Interrupted => {}
        }
        if cancelled() {
            return Err(WaitError::Cancelled);
        }
        pause(backoff.min(budget - elapsed));
        backoff = (backoff * 2).min(MAX_BACKOFF);
        // Cancellation is observed after every sleep, at most one 250ms backoff later.
        if cancelled() {
            return Err(WaitError::Cancelled);
        }
    }
}

#[cfg(target_os = "linux")]
fn probe() -> ProbeOutcome {
    use std::{ffi::{c_uint, c_void}, io, ptr, sync::atomic::{compiler_fence, Ordering}};
    unsafe extern "C" {
        fn getrandom(buffer: *mut c_void, length: usize, flags: c_uint) -> isize;
    }
    // This flag is uniform in the pinned Linux UAPI; no architecture syscall number is used.
    const GRND_NONBLOCK: c_uint = 1;
    let mut bytes = [0u8; 32];
    let count = unsafe { getrandom(bytes.as_mut_ptr().cast(), bytes.len(), GRND_NONBLOCK) };
    // Capture errno before wiping, clocks, cancellation, or any other library operation.
    let error = if count < 0 { Some(io::Error::last_os_error()) } else { None };
    for byte in &mut bytes {
        unsafe { ptr::write_volatile(byte, 0) };
    }
    compiler_fence(Ordering::SeqCst);
    classify(count, error)
}

fn classify(count: isize, error: Option<std::io::Error>) -> ProbeOutcome {
    use std::io;
    match (count, error) {
        (32, None) => ProbeOutcome::FullRead,
        (0, None) => ProbeOutcome::ZeroRead,
        (1..=31, None) => ProbeOutcome::ShortRead,
        (_, Some(error)) => match error.kind() {
            io::ErrorKind::WouldBlock => ProbeOutcome::WouldBlock,
            io::ErrorKind::Interrupted => ProbeOutcome::Interrupted,
            io::ErrorKind::Unsupported => ProbeOutcome::Unavailable,
            _ => ProbeOutcome::PermanentFailure,
        },
        _ => ProbeOutcome::PermanentFailure,
    }
}

/// Tests the production return classifier without a syscall, buffer, or Ready constructor.
#[cfg(any(test, feature = "qualification"))]
pub(crate) fn fixture_classify(count: isize, errno: i32) -> ProbeOutcome {
    classify(count, if count < 0 { Some(std::io::Error::from_raw_os_error(errno)) } else { None })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cold_boot_rng_can_become_ready_after_two_seconds_with_bounded_backoff() {
        use std::cell::Cell;
        let elapsed = Cell::new(Duration::ZERO);
        let probes = Cell::new(0);
        assert_eq!(fixture_wait(MAX_WAIT, || {
            probes.set(probes.get() + 1);
            if elapsed.get() >= Duration::from_secs(10) { ProbeOutcome::FullRead }
            else { ProbeOutcome::WouldBlock }
        }, || elapsed.get(), || false, |delay| {
            assert!(delay <= MAX_BACKOFF); elapsed.set(elapsed.get() + delay);
        }), Ok(()));
        assert!(probes.get() < 50);
        elapsed.set(Duration::ZERO);
        assert_eq!(fixture_wait(MAX_WAIT, || ProbeOutcome::WouldBlock, || elapsed.get(),
            || false, |delay| elapsed.set(elapsed.get()+delay)), Err(WaitError::TimedOut));
        assert_eq!(elapsed.get(), MAX_WAIT);
    }
}
