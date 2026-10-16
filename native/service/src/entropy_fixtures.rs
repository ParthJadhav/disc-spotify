//! Generated return/clock/cancellation policy only; no real entropy or auth.
use crate::entropy_ready::{self, ProbeOutcome as P, WaitError as E};
use serde::Serialize;
use std::{cell::{Cell, RefCell}, collections::VecDeque, rc::Rc, time::Duration};

#[derive(Serialize)]
pub(crate) struct Proof {
    pub checks: u32,
    pub case_count: u32,
    pub production_wait_algorithm_exercised: bool,
    pub scripted_outcomes_only: bool,
    pub generated_admission_callback: bool,
    pub before_ready_admissions: u32,
    pub after_ready_admissions: u32,
    pub startup_ready_admissions: u32,
    pub production_startup_admission_helper_exercised: bool,
    pub actual_signal_guard_restored: bool,
    pub injected_setup_refusal_exercised: bool,
    pub injected_restore_refusal_exercised: bool,
    pub pending_signal_after_restore_refusal_exercised: bool,
    pub pending_signal_before_dispatch_refusal_exercised: bool,
    pub pending_signal_query_refusal_exercised: bool,
    pub startup_admission_checks: u32,
    pub runtime_started: bool,
    pub random_bytes_exposed: bool,
    pub real_authentication: bool,
    pub network_access: bool,
    pub credential_store_accessed: bool,
    pub storage_mutated: bool,
    pub socket_created: bool,
    pub security_rng_qualified: bool,
}

fn fail() -> crate::Failure { crate::Failure::new("entropy_fixture", 9) }
fn check(value: bool, checks: &mut u32) -> crate::Result<()> {
    if !value { return Err(fail()); }
    *checks = checks.checked_add(1).ok_or_else(fail)?;
    Ok(())
}

struct Case {
    outcomes: Vec<P>,
    fallback: P,
    budget_ms: u64,
    advance_probe_ms: u64,
    cancel_at_call: Option<u32>,
    cancel_on_pause: bool,
    clock_sequence: Vec<u64>,
    expected: Result<(), E>,
    probes: u32,
    pauses: Vec<u64>,
    elapsed_ms: u64,
}
impl Case {
    fn one(outcome: P, expected: Result<(), E>) -> Self {
        Self { outcomes: vec![outcome], fallback: outcome, budget_ms: 100,
            advance_probe_ms: 0, cancel_at_call: None, cancel_on_pause: false,
            clock_sequence: Vec::new(), expected, probes: 1, pauses: Vec::new(), elapsed_ms: 0 }
    }
}

// No closure below constructs Session/TLS/runtime, reads a vault, opens a socket,
// or submits auth/network work. The seven counters model those admissions only.
// fixture_wait shares the production wait core but cannot produce opaque Ready.
fn run_case(case: Case, proof: &mut Proof) -> crate::Result<()> {
    let outcomes = Rc::new(RefCell::new(VecDeque::from(case.outcomes)));
    let clock = Rc::new(Cell::new(0u64));
    let sequence = Rc::new(RefCell::new(VecDeque::from(case.clock_sequence)));
    let probes = Rc::new(Cell::new(0u32));
    let pauses = Rc::new(RefCell::new(Vec::<u64>::new()));
    let cancelled = Rc::new(Cell::new(false));
    let cancel_calls = Rc::new(Cell::new(0u32));
    let admissions = Rc::new(Cell::new([0u32; 7]));
    let before = Rc::new(Cell::new(false));
    let result = entropy_ready::fixture_wait(
        Duration::from_millis(case.budget_ms),
        {
            let outcomes = outcomes.clone(); let clock = clock.clone();
            let probes = probes.clone(); let admissions = admissions.clone(); let before = before.clone();
            move || {
                if admissions.get() != [0; 7] { before.set(true); }
                probes.set(probes.get() + 1);
                clock.set(clock.get() + case.advance_probe_ms);
                outcomes.borrow_mut().pop_front().unwrap_or(case.fallback)
            }
        },
        {
            let clock = clock.clone(); let sequence = sequence.clone();
            move || Duration::from_millis(sequence.borrow_mut().pop_front().unwrap_or(clock.get()))
        },
        {
            let cancelled = cancelled.clone(); let calls = cancel_calls.clone();
            move || {
                calls.set(calls.get() + 1);
                cancelled.get() || case.cancel_at_call.is_some_and(|n| calls.get() >= n)
            }
        },
        {
            let clock = clock.clone(); let pauses = pauses.clone(); let cancelled = cancelled.clone();
            let admissions = admissions.clone(); let before = before.clone();
            move |duration| {
                if admissions.get() != [0; 7] { before.set(true); }
                let ms = duration.as_millis() as u64;
                pauses.borrow_mut().push(ms); clock.set(clock.get() + ms);
                if case.cancel_on_pause { cancelled.set(true); }
            }
        },
    );
    check(result == case.expected, &mut proof.checks)?;
    check(probes.get() == case.probes, &mut proof.checks)?;
    check(*pauses.borrow() == case.pauses, &mut proof.checks)?;
    check(clock.get() == case.elapsed_ms, &mut proof.checks)?;
    check(!before.get() && admissions.get() == [0; 7], &mut proof.checks)?;
    // This is explicitly a generated admission callback, not a native auth call.
    let mut callback_calls = 0u32;
    if result.is_ok() { callback_calls += 1; admissions.set([1; 7]); }
    check(callback_calls == u32::from(case.expected.is_ok()), &mut proof.checks)?;
    check(admissions.get() == if case.expected.is_ok() { [1; 7] } else { [0; 7] }, &mut proof.checks)?;
    proof.after_ready_admissions += callback_calls;
    proof.case_count += 1;
    Ok(())
}

pub(crate) fn checks() -> crate::Result<Proof> {
    let mut proof = Proof { checks: 0, case_count: 0,
        production_wait_algorithm_exercised: true, scripted_outcomes_only: true,
        generated_admission_callback: true, before_ready_admissions: 0, after_ready_admissions: 0, startup_ready_admissions: 0,
        production_startup_admission_helper_exercised: false, actual_signal_guard_restored: false,
        injected_setup_refusal_exercised: false, injected_restore_refusal_exercised: false,
        pending_signal_after_restore_refusal_exercised: false,
        pending_signal_before_dispatch_refusal_exercised: false,
        pending_signal_query_refusal_exercised: false,
        startup_admission_checks: 0, runtime_started: false,
        random_bytes_exposed: false, real_authentication: false, network_access: false,
        credential_store_accessed: false, storage_mutated: false, socket_created: false,
        security_rng_qualified: false };
    run_case(Case::one(P::FullRead, Ok(())), &mut proof)?;
    for pending in [P::WouldBlock, P::Interrupted] {
        let mut c = Case::one(pending, Ok(())); c.outcomes = vec![pending, P::FullRead];
        c.probes = 2; c.pauses = vec![20]; c.elapsed_ms = 20;
        run_case(c, &mut proof)?;
    }
    let mut c = Case::one(P::WouldBlock, Ok(()));
    c.outcomes = vec![P::WouldBlock, P::Interrupted, P::FullRead]; c.probes = 3;
    c.pauses = vec![20, 20]; c.elapsed_ms = 40; run_case(c, &mut proof)?;
    for pending in [P::WouldBlock, P::Interrupted] {
        let mut c = Case::one(pending, Err(E::TimedOut)); c.budget_ms = 50;
        c.probes = 3; c.pauses = vec![20, 20, 10]; c.elapsed_ms = 50;
        run_case(c, &mut proof)?;
    }
    for (outcome, error) in [(P::Unavailable, E::Unavailable), (P::PermanentFailure, E::PermanentFailure),
        (P::ZeroRead, E::ZeroRead), (P::ShortRead, E::ShortRead)] {
        run_case(Case::one(outcome, Err(error)), &mut proof)?;
    }
    let mut c = Case::one(P::FullRead, Err(E::Cancelled)); c.cancel_at_call = Some(1); c.probes = 0;
    run_case(c, &mut proof)?;
    let mut c = Case::one(P::WouldBlock, Err(E::Cancelled)); c.cancel_on_pause = true;
    c.pauses = vec![20]; c.elapsed_ms = 20; run_case(c, &mut proof)?;
    // Cancellation after the read and at the final FullRead admission boundary.
    for call in [3, 5] {
        let mut c = Case::one(P::FullRead, Err(E::Cancelled)); c.cancel_at_call = Some(call);
        run_case(c, &mut proof)?;
    }
    let mut c = Case::one(P::FullRead, Err(E::TimedOut)); c.advance_probe_ms = 100; c.elapsed_ms = 100;
    run_case(c, &mut proof)?;
    let mut c = Case::one(P::FullRead, Err(E::Cancelled)); c.advance_probe_ms = 100;
    c.elapsed_ms = 100; c.cancel_at_call = Some(3); run_case(c, &mut proof)?;
    let mut c = Case::one(P::FullRead, Err(E::ClockFault)); c.clock_sequence = vec![20, 19]; c.probes = 0;
    run_case(c, &mut proof)?;
    let mut c = Case::one(P::FullRead, Err(E::ClockFault)); c.clock_sequence = vec![20, 20, 19];
    run_case(c, &mut proof)?;
    // FullRead must retain its post-probe baseline through final admission.
    // A final 12ms sample is later than the origin but earlier than the 15ms
    // post-read sample; checking only the origin would falsely admit it.
    for (clocks, expected, cancel_at_call) in [
        (vec![0, 10, 15, 12], Err(E::ClockFault), None),
        (vec![0, 10, 15, 100], Err(E::TimedOut), None),
        (vec![0, 10, 15, 15], Ok(()), None),
        (vec![0, 10, 15, 15], Err(E::Cancelled), Some(6)),
    ] {
        let mut c = Case::one(P::FullRead, expected);
        c.clock_sequence = clocks; c.cancel_at_call = cancel_at_call;
        run_case(c, &mut proof)?;
    }
    for invalid_budget in [0, 2001] {
        let mut c = Case::one(P::FullRead, Err(E::InvalidBudget)); c.budget_ms = invalid_budget; c.probes = 0;
        run_case(c, &mut proof)?;
    }
    // Actual production return/errno classifier, not a second fixture classifier.
    for (count, errno, expected) in [(32, 0, P::FullRead), (0, 0, P::ZeroRead),
        (7, 0, P::ShortRead), (33, 0, P::PermanentFailure),
        (-1, libc::EAGAIN, P::WouldBlock), (-1, libc::EINTR, P::Interrupted),
        (-1, libc::ENOSYS, P::Unavailable), (-1, libc::EPERM, P::PermanentFailure)] {
        check(entropy_ready::fixture_classify(count, errno) == expected, &mut proof.checks)?;
    }
    // Exercise the actual shared startup admission function and real signal guard.
    // The supplied gate can return only unit; it cannot issue a Ready permit.
    use crate::startup::FixtureFault as F;
    let before = proof.checks;
    for (fault, result, gate_expected, admit_expected, phase, kind) in [
        (F::None, Ok(()), true, true, "entropy_ready", "ready"),
        (F::None, Err(E::TimedOut), true, false, "entropy_ready", "timed_out"),
        (F::None, Err(E::Cancelled), true, false, "entropy_ready", "cancelled"),
        (F::None, Err(E::Unavailable), true, false, "entropy_ready", "unavailable"),
        (F::None, Err(E::PermanentFailure), true, false, "entropy_ready", "permanent_failure"),
        (F::None, Err(E::ZeroRead), true, false, "entropy_ready", "zero_read"),
        (F::None, Err(E::ShortRead), true, false, "entropy_ready", "short_read"),
        (F::None, Err(E::ClockFault), true, false, "entropy_ready", "clock_fault"),
        (F::None, Err(E::InvalidBudget), true, false, "entropy_ready", "invalid_budget"),
        (F::None, Err(E::UnsupportedPlatform), true, false, "entropy_ready", "unsupported_platform"),
        (F::Setup, Ok(()), false, false, "startup_signal", "setup_failed"),
        (F::Restore, Ok(()), true, false, "startup_signal", "restore_failed"),
        (F::CancelAfterRestore, Ok(()), true, false, "entropy_ready", "cancelled"),
        (F::PendingAfterRestore, Ok(()), true, false, "entropy_ready", "cancelled"),
        (F::PendingBeforeDispatch, Ok(()), true, false, "entropy_ready", "cancelled"),
        (F::PendingQuery, Ok(()), true, false, "startup_signal", "pending_query_failed"),
    ] {
        let calls = Cell::new(0u32);
        let observation = crate::startup::fixture_admission(|| { calls.set(calls.get() + 1); result }, fault)?;
        check(calls.get() == u32::from(gate_expected), &mut proof.checks)?;
        check(observation.gate_called == gate_expected, &mut proof.checks)?;
        check(observation.callback_admitted == admit_expected, &mut proof.checks)?;
        check(observation.signal_guard_restored, &mut proof.checks)?;
        check(observation.phase == phase && observation.kind == kind, &mut proof.checks)?;
        proof.startup_ready_admissions += u32::from(observation.callback_admitted);
        proof.case_count += 1;
    }
    proof.startup_admission_checks = proof.checks - before;
    proof.production_startup_admission_helper_exercised = true;
    proof.actual_signal_guard_restored = true;
    proof.injected_setup_refusal_exercised = true;
    proof.injected_restore_refusal_exercised = true;
    proof.pending_signal_after_restore_refusal_exercised = true;
    proof.pending_signal_before_dispatch_refusal_exercised = true;
    proof.pending_signal_query_refusal_exercised = true;
    Ok(proof)
}
