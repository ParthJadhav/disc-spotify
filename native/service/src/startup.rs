//! Fail-closed startup admission before Tokio or security/account owners exist.
use crate::entropy_ready::WaitError;
use std::future::Future;

#[derive(Clone, Copy)]
pub(crate) enum StartupError {
    Entropy(WaitError),
    SignalSetup,
    SignalRestore,
    SignalQuery,
    Cancelled,
    Runtime,
}

impl StartupError {
    pub(crate) fn diagnostic(self) -> (&'static str, &'static str) {
        match self {
            Self::Entropy(error) => ("entropy_ready", match error {
                WaitError::Cancelled => "cancelled",
                WaitError::TimedOut => "timed_out",
                WaitError::Unavailable => "unavailable",
                WaitError::PermanentFailure => "permanent_failure",
                WaitError::ZeroRead => "zero_read",
                WaitError::ShortRead => "short_read",
                WaitError::ClockFault => "clock_fault",
                WaitError::InvalidBudget => "invalid_budget",
                #[cfg(any(not(target_os = "linux"), test, feature = "qualification"))]
                WaitError::UnsupportedPlatform => "unsupported_platform",
            }),
            Self::SignalSetup => ("startup_signal", "setup_failed"),
            Self::SignalRestore => ("startup_signal", "restore_failed"),
            Self::SignalQuery => ("startup_signal", "pending_query_failed"),
            Self::Cancelled => ("entropy_ready", "cancelled"),
            Self::Runtime => ("startup_runtime", "construction_failed"),
        }
    }
}

pub(crate) fn run<F: Future<Output = ()>>(
    dispatch: impl FnOnce() -> F,
) -> Result<(), StartupError> {
    #[cfg(not(target_os = "linux"))]
    {
        let _ = dispatch;
        Err(StartupError::Entropy(WaitError::UnsupportedPlatform))
    }
    #[cfg(target_os = "linux")]
    {
        guarded(
            || crate::entropy_ready::wait(signals::cancelled).map_err(StartupError::Entropy),
            FixtureFault::None,
            |ready| {
                // The actual wait is the only source of this opaque permit.
                let _ready = ready;
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .map_err(|_| StartupError::Runtime)?;
                // An inherited blocked signal may arrive during Builder::build
                // without invoking the atomic handler. Query pending signals
                // at the same final boundary used by the guarded fixture.
                dispatch_if_admitted(|| { runtime.block_on(dispatch()); Ok(()) })
            },
        ).0
    }
}

// Ordinary production entry always fixes this argument to None. The only
// scripted entry is guarded again here and never returns a Ready permit.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum FixtureFault {
    None, Setup, Restore, CancelAfterRestore,
    PendingAfterRestore,
    #[cfg(any(test, feature = "qualification"))]
    PendingBeforeDispatch,
    PendingQuery,
}

#[cfg(any(test, feature = "qualification"))]
pub(crate) struct FixtureObservation {
    pub gate_called: bool,
    pub callback_admitted: bool,
    pub signal_guard_restored: bool,
    pub phase: &'static str,
    pub kind: &'static str,
}

#[cfg(any(test, feature = "qualification"))]
pub(crate) fn fixture_admission(
    gate: impl FnOnce() -> Result<(), WaitError>,
    fault: FixtureFault,
) -> crate::Result<FixtureObservation> {
    crate::host_only(true)?;
    #[cfg(not(target_os = "linux"))]
    { let _ = (gate, fault); Err(crate::Failure::new("entropy_fixture", 9)) }
    #[cfg(target_os = "linux")]
    {
        let mut gate_called = false;
        let mut callback_admitted = false;
        let pending = if matches!(fault, FixtureFault::PendingAfterRestore | FixtureFault::PendingBeforeDispatch) {
            Some(signals::PendingFixture::begin().map_err(|_| crate::Failure::new("entropy_fixture", 9))?)
        } else { None };
        let (result, signal_guard_restored) = guarded(
            || { gate_called = true; gate().map_err(StartupError::Entropy) },
            fault,
            |()| {
                if fault == FixtureFault::PendingBeforeDispatch { signals::send_pending()?; }
                dispatch_if_admitted(|| { callback_admitted = true; Ok(()) })
            },
        );
        // Consume only this hook's owned pending SIGTERM before restoring the
        // fixture caller's mask. No signal or changed mask escapes a case.
        if let Some(pending) = pending {
            pending.finish().map_err(|_| crate::Failure::new("entropy_fixture", 9))?;
        }
        let (phase, kind) = match result {
            Ok(()) => ("entropy_ready", "ready"),
            Err(error) => error.diagnostic(),
        };
        Ok(FixtureObservation { gate_called, callback_admitted,
            signal_guard_restored, phase, kind })
    }
}

#[cfg(target_os = "linux")]
fn guarded<R, T>(
    gate: impl FnOnce() -> Result<R, StartupError>,
    fault: FixtureFault,
    callback: impl FnOnce(R) -> Result<T, StartupError>,
) -> (Result<T, StartupError>, bool) {
    let guard = match signals::Guard::install() {
        Ok(guard) => guard,
        Err(error) => return (Err(error), false),
    };
    let ready = if fault == FixtureFault::Setup {
        Err(StartupError::SignalSetup)
    } else { gate() };
    // Always restore actual signal ownership, including every injected failure.
    let actual_restored = guard.restore();
    let restored_ok = actual_restored.is_ok();
    let restored = if fault == FixtureFault::Restore && restored_ok {
        Err(StartupError::SignalRestore)
    } else { actual_restored };
    if fault == FixtureFault::CancelAfterRestore { signals::cancel(); }
    let result = (|| {
        if signals::cancelled() { return Err(StartupError::Cancelled); }
        restored?;
        let ready = ready?;
        if fault == FixtureFault::PendingAfterRestore { signals::send_pending()?; }
        if fault == FixtureFault::PendingQuery {
            signals::admission_from(Err(StartupError::SignalQuery))?;
        } else { signals::admission()?; }
        callback(ready)
    })();
    (result, restored_ok)
}

#[cfg(target_os = "linux")]
fn dispatch_if_admitted<T>(dispatch: impl FnOnce() -> Result<T, StartupError>) -> Result<T, StartupError> {
    signals::admission()?;
    dispatch()
}

#[cfg(target_os = "linux")]
mod signals {
    use super::StartupError;
    use std::sync::atomic::{AtomicBool, Ordering};

    static CANCELLED: AtomicBool = AtomicBool::new(false);

    extern "C" fn interrupt(_: libc::c_int) {
        CANCELLED.store(true, Ordering::SeqCst);
    }

    pub(super) fn cancelled() -> bool {
        CANCELLED.load(Ordering::SeqCst)
    }

    pub(super) fn cancel() { CANCELLED.store(true, Ordering::SeqCst); }

    fn pending() -> Result<bool, StartupError> {
        let mut pending: libc::sigset_t = unsafe { std::mem::zeroed() };
        if unsafe { libc::sigpending(&mut pending) } != 0 { return Err(StartupError::SignalQuery); }
        let interrupt = unsafe { libc::sigismember(&pending, libc::SIGINT) };
        let terminate = unsafe { libc::sigismember(&pending, libc::SIGTERM) };
        if interrupt < 0 || terminate < 0 { return Err(StartupError::SignalQuery); }
        Ok(interrupt == 1 || terminate == 1)
    }

    pub(super) fn admission() -> Result<(), StartupError> { admission_from(pending()) }

    pub(super) fn admission_from(pending: Result<bool, StartupError>) -> Result<(), StartupError> {
        if cancelled() { return Err(StartupError::Cancelled); }
        if pending? { cancel(); }
        if cancelled() { Err(StartupError::Cancelled) } else { Ok(()) }
    }

    // Called only by the hostguarded fixture faults. The production call fixes
    // Fault::None and cannot block or synthesize a signal through this hook.
    pub(super) fn send_pending() -> Result<(), StartupError> {
        if unsafe { libc::kill(libc::getpid(), libc::SIGTERM) } != 0 {
            return Err(StartupError::SignalSetup);
        }
        Ok(())
    }

    #[cfg(any(test, feature = "qualification"))]
    pub(super) struct PendingFixture {
        original_mask: libc::sigset_t,
        controlled: libc::sigset_t,
        old_int: libc::sigaction,
        old_term: libc::sigaction,
    }

    #[cfg(any(test, feature = "qualification"))]
    fn same_mask(left: &libc::sigset_t, right: &libc::sigset_t) -> Result<bool, StartupError> {
        for signal in 1..=libc::SIGRTMAX() {
            let before = unsafe { libc::sigismember(left, signal) };
            let after = unsafe { libc::sigismember(right, signal) };
            if before < 0 || after < 0 { return Err(StartupError::SignalQuery); }
            if before != after { return Ok(false); }
        }
        Ok(true)
    }

    #[cfg(any(test, feature = "qualification"))]
    fn same_action(left: &libc::sigaction, right: &libc::sigaction) -> Result<bool, StartupError> {
        Ok(left.sa_sigaction == right.sa_sigaction && left.sa_flags == right.sa_flags
            && left.sa_restorer.map(|function| function as usize) == right.sa_restorer.map(|function| function as usize)
            && same_mask(&left.sa_mask, &right.sa_mask)?)
    }

    #[cfg(any(test, feature = "qualification"))]
    impl PendingFixture {
        pub(super) fn begin() -> Result<Self, StartupError> {
            let mut controlled: libc::sigset_t = unsafe { std::mem::zeroed() };
            let mut original_mask: libc::sigset_t = unsafe { std::mem::zeroed() };
            if unsafe { libc::sigemptyset(&mut controlled) } != 0
                || unsafe { libc::sigaddset(&mut controlled, libc::SIGTERM) } != 0
                || unsafe { libc::sigprocmask(libc::SIG_BLOCK, &controlled, &mut original_mask) } != 0
            { return Err(StartupError::SignalSetup); }
            let mut old_int: libc::sigaction = unsafe { std::mem::zeroed() };
            let mut old_term: libc::sigaction = unsafe { std::mem::zeroed() };
            let captured = unsafe { libc::sigaction(libc::SIGINT, std::ptr::null(), &mut old_int) } == 0
                && unsafe { libc::sigaction(libc::SIGTERM, std::ptr::null(), &mut old_term) } == 0;
            let fixture = Self { original_mask, controlled, old_int, old_term };
            // Never consume a pending signal inherited from the caller.
            let existing = pending();
            if !captured || !matches!(existing, Ok(false)) {
                if unsafe { libc::sigprocmask(libc::SIG_SETMASK, &fixture.original_mask, std::ptr::null_mut()) } != 0 {
                    return Err(StartupError::SignalRestore);
                }
                return Err(if captured { StartupError::Cancelled } else { StartupError::SignalSetup });
            }
            Ok(fixture)
        }

        pub(super) fn finish(self) -> Result<(), StartupError> {
            let mut information: libc::siginfo_t = unsafe { std::mem::zeroed() };
            let zero = libc::timespec { tv_sec: 0, tv_nsec: 0 };
            let received = unsafe { libc::sigtimedwait(&self.controlled, &mut information, &zero) };
            let owned = received == libc::SIGTERM && unsafe { information.si_pid() } == unsafe { libc::getpid() };
            let empty = matches!(pending(), Ok(false));
            let mut current_int: libc::sigaction = unsafe { std::mem::zeroed() };
            let mut current_term: libc::sigaction = unsafe { std::mem::zeroed() };
            let captured = unsafe { libc::sigaction(libc::SIGINT, std::ptr::null(), &mut current_int) } == 0
                && unsafe { libc::sigaction(libc::SIGTERM, std::ptr::null(), &mut current_term) } == 0;
            let actions = captured && matches!(same_action(&self.old_int, &current_int), Ok(true))
                && matches!(same_action(&self.old_term, &current_term), Ok(true));
            // Restore regardless of any consumed-signal/query failure.
            let restored = unsafe { libc::sigprocmask(libc::SIG_SETMASK, &self.original_mask, std::ptr::null_mut()) } == 0;
            if !owned || !empty || !actions || !restored { return Err(StartupError::SignalRestore); }
            let mut current: libc::sigset_t = unsafe { std::mem::zeroed() };
            if unsafe { libc::sigprocmask(libc::SIG_BLOCK, std::ptr::null(), &mut current) } != 0 {
                return Err(StartupError::SignalQuery);
            }
            if !same_mask(&self.original_mask, &current)? { return Err(StartupError::SignalRestore); }
            Ok(())
        }
    }

    pub(super) struct Guard {
        mask: libc::sigset_t,
        controlled: libc::sigset_t,
        old_int: Option<libc::sigaction>,
        old_term: Option<libc::sigaction>,
    }

    impl Guard {
        pub(super) fn install() -> Result<Self, StartupError> {
            // Installation happens before any runtime/thread creation. Block
            // these signals while replacing dispositions; pending signals are
            // cancellation too, including signals inherited as blocked.
            let mut controlled: libc::sigset_t = unsafe { std::mem::zeroed() };
            if unsafe { libc::sigemptyset(&mut controlled) } != 0
                || unsafe { libc::sigaddset(&mut controlled, libc::SIGINT) } != 0
                || unsafe { libc::sigaddset(&mut controlled, libc::SIGTERM) } != 0
            {
                return Err(StartupError::SignalSetup);
            }
            let mut mask: libc::sigset_t = unsafe { std::mem::zeroed() };
            if unsafe { libc::sigprocmask(libc::SIG_BLOCK, &controlled, &mut mask) } != 0 {
                return Err(StartupError::SignalSetup);
            }
            CANCELLED.store(false, Ordering::SeqCst);
            let mut guard = Self { mask, controlled, old_int: None, old_term: None };
            let mut action: libc::sigaction = unsafe { std::mem::zeroed() };
            action.sa_sigaction = interrupt as *const () as libc::sighandler_t;
            let mut old: libc::sigaction = unsafe { std::mem::zeroed() };
            let setup = unsafe { libc::sigemptyset(&mut action.sa_mask) } == 0
                && unsafe { libc::sigaction(libc::SIGINT, &action, &mut old) } == 0;
            if setup {
                guard.old_int = Some(old);
                let mut old: libc::sigaction = unsafe { std::mem::zeroed() };
                if unsafe { libc::sigaction(libc::SIGTERM, &action, &mut old) } == 0 {
                    guard.old_term = Some(old);
                }
            }
            let installed = guard.old_int.is_some() && guard.old_term.is_some();
            let pending = guard.latch_pending();
            if !installed || pending.is_err()
                || unsafe { libc::sigprocmask(libc::SIG_UNBLOCK, &guard.controlled, std::ptr::null_mut()) } != 0
            {
                let restored = guard.restore();
                if cancelled() { return Err(StartupError::Cancelled); }
                restored?;
                return Err(StartupError::SignalSetup);
            }
            Ok(guard)
        }

        fn latch_pending(&self) -> Result<(), StartupError> {
            if pending().map_err(|_| StartupError::SignalRestore)? { cancel(); }
            Ok(())
        }

        pub(super) fn restore(self) -> Result<(), StartupError> {
            let mut failed = unsafe {
                libc::sigprocmask(libc::SIG_BLOCK, &self.controlled, std::ptr::null_mut())
            } != 0;
            failed |= self.latch_pending().is_err();
            if let Some(action) = self.old_term {
                failed |= unsafe { libc::sigaction(libc::SIGTERM, &action, std::ptr::null_mut()) } != 0;
            }
            if let Some(action) = self.old_int {
                failed |= unsafe { libc::sigaction(libc::SIGINT, &action, std::ptr::null_mut()) } != 0;
            }
            // Catch signals arriving during either restoration syscall before
            // releasing the temporary mask; preserve the caller's exact mask.
            failed |= self.latch_pending().is_err();
            failed |= unsafe { libc::sigprocmask(libc::SIG_SETMASK, &self.mask, std::ptr::null_mut()) } != 0;
            if failed { Err(StartupError::SignalRestore) } else { Ok(()) }
        }
    }
}
