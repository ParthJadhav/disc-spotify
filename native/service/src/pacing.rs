//! Audio-rate scheduling for the qualification discard sink, never an ALSA driver.
use std::time::Duration;

pub const SAMPLE_RATE: u64 = 44_100;
pub const CHANNELS: usize = 2;
pub const MAX_PACKET_FRAMES: u64 = 4_096;
pub const MAX_QUALIFICATION_FRAMES: u64 = SAMPLE_RATE * 120;
// Recover brief decode/scheduler stalls without permanently spending receiver
// buffering. Never repay an unbounded outage as a burst of stale audio.
const MAX_CATCH_UP: Duration = Duration::from_millis(100);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Closed,
    NotRunning,
    Busy,
    Epoch,
    Clock,
    Packet,
    Overflow,
    Limit,
    StalePlan,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Plan {
    epoch: u64,
    nonce: u64,
    frames: u64,
    clock_frames: u64,
    anchor: Duration,
    deadline: Duration,
}
impl Plan {
    pub fn deadline(&self) -> Duration {
        self.deadline
    }
}

#[derive(Default)]
pub struct Pacer {
    epoch: Option<u64>,
    running: bool,
    closed: bool,
    nonce: u64,
    pending: Option<u64>,
    anchor: Duration,
    last_clock: Duration,
    deadline: Duration,
    clock_frames: u64,
    admitted: u64,
    persistent: bool,
}
impl Pacer {
    pub fn persistent() -> Self {
        Self {
            persistent: true,
            ..Default::default()
        }
    }
    pub fn start(&mut self, epoch: u64, now: Duration) -> Result<(), Error> {
        if self.closed {
            return Err(Error::Closed);
        }
        if self.running || self.pending.is_some() {
            return Err(Error::Busy);
        }
        if self.epoch.is_some_and(|old| epoch < old) {
            return Err(Error::Epoch);
        }
        if now < self.last_clock {
            return Err(Error::Clock);
        }
        if self.epoch != Some(epoch) {
            self.admitted = 0;
        }
        self.epoch = Some(epoch);
        self.running = true;
        self.anchor = now;
        self.last_clock = now;
        self.deadline = now;
        self.clock_frames = 0;
        Ok(())
    }
    pub fn reserve(&mut self, epoch: u64, frames: u64, now: Duration) -> Result<Plan, Error> {
        if self.closed {
            return Err(Error::Closed);
        }
        if !self.running {
            return Err(Error::NotRunning);
        }
        if self.epoch != Some(epoch) {
            return Err(Error::Epoch);
        }
        if self.pending.is_some() {
            return Err(Error::Busy);
        }
        if !(1..=MAX_PACKET_FRAMES).contains(&frames) {
            return Err(Error::Packet);
        }
        if now < self.last_clock {
            return Err(Error::Clock);
        }
        let admitted = self.admitted.checked_add(frames).ok_or(Error::Overflow)?;
        if !self.persistent && admitted > MAX_QUALIFICATION_FRAMES {
            return Err(Error::Limit);
        }
        // Ordinary decode/ACK work belongs inside the next packet's audio time.
        // Compare against its projected end, not the previous packet's end.
        let projected_frames = self.clock_frames.checked_add(frames).ok_or(Error::Overflow)?;
        let duration = |count: u64| -> Result<Duration, Error> {
            let nanos = (count as u128)
                .checked_mul(1_000_000_000)
                .ok_or(Error::Overflow)? / SAMPLE_RATE as u128;
            let nanos: u64 = nanos.try_into().map_err(|_| Error::Overflow)?;
            Ok(Duration::from_nanos(nanos))
        };
        let projected = self.anchor.checked_add(duration(projected_frames)?)
            .ok_or(Error::Overflow)?;
        // Start/resume keeps the original one-packet lead-in. While running,
        // brief lateness keeps the media clock: overdue packets leave immediately
        // until caught up. A longer outage rebases to NOW, not now + one more
        // packet, so we do not amplify the stall with an unnecessary extra wait.
        let (anchor, clock_frames, deadline) = if self.clock_frames == 0 {
            (now, frames, now.checked_add(duration(frames)?).ok_or(Error::Overflow)?)
        } else if now.saturating_sub(projected) > MAX_CATCH_UP {
            (now.checked_sub(duration(frames)?).ok_or(Error::Clock)?, frames, now)
        } else {
            (self.anchor, projected_frames, projected)
        };
        let nonce = self.nonce.checked_add(1).ok_or(Error::Overflow)?;
        self.last_clock = now;
        self.nonce = nonce;
        self.pending = Some(nonce);
        Ok(Plan {
            epoch,
            nonce,
            frames,
            clock_frames,
            anchor,
            deadline,
        })
    }
    pub fn commit(&mut self, plan: Plan, now: Duration) -> Result<(), Error> {
        if self.closed {
            return Err(Error::Closed);
        }
        if !self.running {
            return Err(Error::NotRunning);
        }
        if self.epoch != Some(plan.epoch) || self.pending != Some(plan.nonce) {
            return Err(Error::StalePlan);
        }
        if now < plan.deadline || now < self.last_clock {
            return Err(Error::Clock);
        }
        self.admitted = self
            .admitted
            .checked_add(plan.frames)
            .ok_or(Error::Overflow)?;
        self.clock_frames = plan.clock_frames;
        self.anchor = plan.anchor;
        self.deadline = plan.deadline;
        self.last_clock = now;
        self.pending = None;
        Ok(())
    }
    pub fn cancel(&mut self, plan: Plan) -> Result<(), Error> {
        if self.epoch != Some(plan.epoch) || self.pending != Some(plan.nonce) {
            return Err(Error::StalePlan);
        }
        self.pending = None;
        Ok(())
    }
    pub fn stop(&mut self) {
        self.running = false;
        self.pending = None;
    }
    pub fn close(&mut self) {
        self.stop();
        self.closed = true;
    }
    pub fn admitted_frames(&self) -> u64 {
        self.admitted
    }
    pub(crate) fn exhaust_fixture(&mut self) {
        self.admitted = MAX_QUALIFICATION_FRAMES;
    }
}

pub fn packet_frames(samples: &[f64]) -> Result<u64, Error> {
    if samples.len() % CHANNELS != 0
        || samples.len() > MAX_PACKET_FRAMES as usize * CHANNELS
        || samples.iter().any(|sample| !sample.is_finite())
    {
        return Err(Error::Packet);
    }
    Ok((samples.len() / CHANNELS) as u64)
}

pub fn fixture_checks() -> Result<u32, Error> {
    let mut checks = 0;
    let mut check = |value: bool| {
        checks += 1;
        if value { Ok(()) } else { Err(Error::Packet) }
    };
    let mut p = Pacer::default();
    check(p.reserve(1, 1, Duration::ZERO).is_err())?;
    p.start(1, Duration::ZERO)?;
    let first = p.reserve(1, 441, Duration::ZERO)?;
    check(first.deadline() == Duration::from_millis(10))?;
    check(p.admitted_frames() == 0)?;
    check(p.reserve(1, 1, Duration::ZERO) == Err(Error::Busy))?;
    check(p.commit(first, Duration::from_millis(9)) == Err(Error::Clock))?;
    p.commit(first, Duration::from_millis(10))?;
    check(p.admitted_frames() == 441)?;
    check(p.commit(first, Duration::from_millis(10)) == Err(Error::StalePlan))?;
    let second = p.reserve(1, 441, Duration::from_millis(10))?;
    check(second.deadline() == Duration::from_millis(20))?;
    p.cancel(second)?;
    check(p.admitted_frames() == 441)?;
    let pending = p.reserve(1, 441, Duration::from_millis(10))?;
    p.stop();
    check(p.commit(pending, Duration::from_millis(20)) == Err(Error::NotRunning))?;
    p.start(1, Duration::from_secs(30))?;
    let resumed = p.reserve(1, 441, Duration::from_secs(30))?;
    check(resumed.deadline() == Duration::from_millis(30_010))?;
    p.commit(resumed, resumed.deadline())?;
    check(p.admitted_frames() == 882)?;
    let late = p.reserve(1, 441, Duration::from_secs(40))?;
    check(late.deadline() == Duration::from_secs(40))?;
    p.commit(late, late.deadline())?;
    check(p.reserve(0, 1, Duration::from_secs(41)) == Err(Error::Epoch))?;
    check(p.reserve(1, 0, Duration::from_secs(41)) == Err(Error::Packet))?;
    check(p.reserve(1, MAX_PACKET_FRAMES + 1, Duration::from_secs(41)) == Err(Error::Packet))?;
    check(p.reserve(1, 1, Duration::ZERO) == Err(Error::Clock))?;
    p.stop();
    p.start(2, Duration::from_secs(42))?;
    check(p.admitted_frames() == 0)?;
    check(p.cancel(late) == Err(Error::StalePlan))?;
    let stale = p.reserve(2, 441, Duration::from_secs(42))?;
    p.stop();
    p.start(3, Duration::from_secs(43))?;
    check(p.commit(stale, Duration::from_secs(43)) == Err(Error::StalePlan))?;
    check(packet_frames(&[]) == Ok(0))?;
    check(packet_frames(&[0.0, 1.0]) == Ok(1))?;
    check(packet_frames(&[0.0]) == Err(Error::Packet))?;
    check(packet_frames(&[f64::NAN, 0.0]) == Err(Error::Packet))?;
    check(packet_frames(&[f64::INFINITY, 0.0]) == Err(Error::Packet))?;
    check(packet_frames(&vec![0.0; MAX_PACKET_FRAMES as usize * 2 + 2]) == Err(Error::Packet))?;
    p.close();
    check(p.start(4, Duration::from_secs(44)) == Err(Error::Closed))?;
    check(p.reserve(3, 441, Duration::from_secs(44)) == Err(Error::Closed))?;
    let mut exact = Pacer::default();
    exact.start(1, Duration::ZERO)?;
    for _ in 0..SAMPLE_RATE {
        let a = exact.reserve(1, 1, exact.deadline)?;
        exact.commit(a, a.deadline())?;
    }
    check(exact.deadline == Duration::from_secs(1))?;
    check(exact.admitted_frames() == SAMPLE_RATE)?;
    exact.admitted = MAX_QUALIFICATION_FRAMES;
    check(exact.reserve(1, 1, Duration::from_secs(1)) == Err(Error::Limit))?;
    exact.admitted = 0;
    exact.nonce = u64::MAX;
    check(exact.reserve(1, 1, Duration::from_secs(1)) == Err(Error::Overflow))?;
    let mut overflow = Pacer::default();
    overflow.start(1, Duration::MAX)?;
    check(overflow.reserve(1, 1, Duration::MAX) == Err(Error::Overflow))?;
    Ok(checks)
}

/// More than two minutes of admitted pacing, using arithmetic clock advances only.
pub fn persistent_fixture_checks() -> Result<u32,Error> {
    let mut persistent=Pacer::persistent();persistent.start(1,Duration::ZERO)?;
    let mut now=Duration::ZERO;
    for _ in 0..2000 {let plan=persistent.reserve(1,4096,now)?;now=plan.deadline();persistent.commit(plan,now)?;}
    if now<=Duration::from_secs(120)||persistent.admitted_frames()!=8_192_000 {return Err(Error::Packet);}
    persistent.stop();persistent.start(1,now)?;let plan=persistent.reserve(1,4096,now)?;persistent.commit(plan,plan.deadline())?;
    if persistent.admitted_frames()!=8_196_096 {return Err(Error::Packet);}
    if persistent.reserve(1,MAX_PACKET_FRAMES+1,plan.deadline())!=Err(Error::Packet) {return Err(Error::Packet);}
    persistent.admitted=u64::MAX;
    if persistent.reserve(1,1,plan.deadline())!=Err(Error::Overflow) {return Err(Error::Packet);}
    let mut bounded=Pacer::default();bounded.start(1,Duration::ZERO)?;bounded.exhaust_fixture();
    if bounded.reserve(1,1,Duration::ZERO)!=Err(Error::Limit) {return Err(Error::Packet);}
    Ok(5)
}

/// Fake-clock regressions include real post-deadline work, not just perfect clocks.
pub fn clock_fixture_checks() -> Result<u32, Error> {
    let mut checks = 0u32;
    let mut check = |valid: bool| -> Result<(), Error> {
        if !valid { return Err(Error::Packet); }
        checks = checks.checked_add(1).ok_or(Error::Overflow)?;
        Ok(())
    };
    let mut p = Pacer::persistent();
    p.start(1, Duration::ZERO)?;
    let first = p.reserve(1, 441, Duration::from_millis(3))?;
    check(first.deadline() == Duration::from_millis(13))?;
    p.commit(first, Duration::from_millis(14))?;
    let second = p.reserve(1, 441, Duration::from_millis(14))?;
    check(second.deadline() == Duration::from_millis(23))?;
    p.commit(second, Duration::from_millis(24))?;
    let third = p.reserve(1, 441, Duration::from_millis(24))?;
    check(third.deadline() == Duration::from_millis(33))?;
    p.commit(third, Duration::from_millis(34))?;
    check(p.admitted_frames() == 1323)?;
    // Equality is on time, not a missed deadline. The following packet advances.
    let on_time = p.reserve(1, 441, Duration::from_millis(43))?;
    check(on_time.deadline() == Duration::from_millis(43))?;
    p.commit(on_time, Duration::from_millis(43))?;
    let after = p.reserve(1, 441, Duration::from_millis(43))?;
    check(after.deadline() == Duration::from_millis(53))?;
    p.cancel(after)?;
    check(p.admitted_frames() == 1764)?;
    // A short deadline miss keeps the media clock instead of adding a full wait.
    let late = p.reserve(1, 441, Duration::from_millis(100))?;
    check(late.deadline() == Duration::from_millis(53))?;
    p.cancel(late)?;
    let retry = p.reserve(1, 441, Duration::from_millis(100))?;
    check(retry.deadline() == Duration::from_millis(53))?;
    p.commit(retry, Duration::from_millis(100))?;
    let following = p.reserve(1, 441, Duration::from_millis(110))?;
    check(following.deadline() == Duration::from_millis(63))?;
    p.stop();
    check(p.commit(following, following.deadline()) == Err(Error::NotRunning))?;
    p.start(1, Duration::from_secs(1))?;
    let resume = p.reserve(1, 441, Duration::from_millis(1003))?;
    check(resume.deadline() == Duration::from_millis(1013))?;
    p.cancel(resume)?;
    let after_cancel = p.reserve(1, 441, Duration::from_millis(1004))?;
    check(after_cancel.deadline() == Duration::from_millis(1014))?;
    p.commit(after_cancel, after_cancel.deadline())?;
    check(p.reserve(1, 441, Duration::from_millis(1013)) == Err(Error::Clock))?;
    // 130 content seconds, each ACK finishing 1ms after its scheduled deadline.
    // Old scheduling adds that cost every time; corrected scheduling does not.
    let mut sequence = Pacer::persistent();
    sequence.start(1, Duration::ZERO)?;
    let mut now = Duration::ZERO;
    for index in 1..=13_000u64 {
        let plan = sequence.reserve(1, 441, now)?;
        check(plan.deadline() == Duration::from_millis(index * 10)
            && plan.deadline() > now && sequence.admitted_frames() == (index - 1) * 441)?;
        now = plan.deadline().checked_add(Duration::from_millis(1)).ok_or(Error::Overflow)?;
        sequence.commit(plan, now)?;
    }
    check(now == Duration::from_millis(130001) && sequence.admitted_frames() == 5_733_000)?;
    // A mixed packet length must project its own duration, not the old one.
    let next = sequence.reserve(1, 882, now)?;
    check(next.deadline() == Duration::from_millis(130020))?;
    sequence.cancel(next)?;
    let before = sequence.admitted_frames();
    let missed = sequence.reserve(1, 882, Duration::from_millis(130021))?;
    check(missed.deadline() == Duration::from_millis(130020))?;
    sequence.cancel(missed)?;
    let long_retry = sequence.reserve(1, 882, Duration::from_millis(130021))?;
    check(long_retry.deadline() == Duration::from_millis(130020))?;
    sequence.cancel(long_retry)?;
    check(sequence.admitted_frames() == before)?;
    sequence.clock_frames = u64::MAX;
    check(sequence.reserve(1, 1, Duration::from_millis(130041)) == Err(Error::Overflow))?;
    let mut bounded = Pacer::default();
    bounded.start(1, Duration::ZERO)?;
    bounded.exhaust_fixture();
    check(bounded.reserve(1, 1, Duration::ZERO) == Err(Error::Limit))?;
    let mut overflow = Pacer::persistent();
    overflow.start(1, Duration::MAX)?;
    check(overflow.reserve(1, 1, Duration::MAX) == Err(Error::Overflow))?;
    Ok(checks)
}

#[cfg(test)]
mod jitter_tests {
    use super::*;

    #[test]
    fn periodic_decode_stalls_do_not_accumulate_media_clock_drift() {
        let mut p = Pacer::persistent();
        p.start(1, Duration::ZERO).unwrap();
        let mut now = Duration::ZERO;
        let mut frames = 0u64;
        for i in 0..20_000 {
            // Short Vorbis blocks make even ordinary scheduler jitter matter.
            let packet = if i % 5 == 0 { 128 } else { 1024 };
            if i != 0 && i % 71 == 0 { now += Duration::from_millis(35); }
            let plan = p.reserve(1, packet, now).unwrap();
            frames += packet;
            let media_end = Duration::from_nanos((frames as u128 * 1_000_000_000 / SAMPLE_RATE as u128) as u64);
            assert_eq!(plan.deadline(), media_end);
            now = now.max(plan.deadline()) + Duration::from_micros(200);
            p.commit(plan, now).unwrap();
        }
        let media_end = Duration::from_nanos((frames as u128 * 1_000_000_000 / SAMPLE_RATE as u128) as u64);
        assert!(now - media_end < Duration::from_millis(1));
        assert_eq!(p.admitted_frames(), frames);
    }

    #[test]
    fn long_outage_releases_one_packet_now_then_returns_to_audio_rate() {
        let mut p = Pacer::persistent();
        p.start(1, Duration::ZERO).unwrap();
        let first = p.reserve(1, 441, Duration::ZERO).unwrap();
        p.commit(first, first.deadline()).unwrap();
        let late = p.reserve(1, 441, Duration::from_secs(5)).unwrap();
        assert_eq!(late.deadline(), Duration::from_secs(5));
        p.cancel(late).unwrap();
        assert_eq!(p.admitted_frames(), 441);
        let retry = p.reserve(1, 441, Duration::from_secs(5)).unwrap();
        p.commit(retry, Duration::from_secs(5)).unwrap();
        let next = p.reserve(1, 441, Duration::from_secs(5)).unwrap();
        assert_eq!(next.deadline(), Duration::from_millis(5010));
        p.stop();
        assert_eq!(p.commit(next, next.deadline()), Err(Error::NotRunning));
        p.start(1, Duration::from_secs(6)).unwrap();
        assert_eq!(p.reserve(1, 441, Duration::from_secs(6)).unwrap().deadline(), Duration::from_millis(6010));
    }

    #[test]
    fn catch_up_budget_boundary_is_bounded() {
        for (now_ms, deadline_ms) in [(120, 20), (121, 121)] {
            let mut p = Pacer::persistent();
            p.start(1, Duration::ZERO).unwrap();
            let first = p.reserve(1, 441, Duration::ZERO).unwrap();
            p.commit(first, first.deadline()).unwrap();
            let late = p.reserve(1, 441, Duration::from_millis(now_ms)).unwrap();
            assert_eq!(late.deadline(), Duration::from_millis(deadline_ms));
        }
    }

    #[test]
    fn delayed_commit_does_not_replay_unbounded_clock_debt() {
        let mut p = Pacer::persistent();
        p.start(1, Duration::ZERO).unwrap();
        let first = p.reserve(1, 441, Duration::ZERO).unwrap();
        // A delayed wakeup or ACK differs from decode stalling before reserve.
        p.commit(first, Duration::from_secs(5)).unwrap();
        let overdue = p.reserve(1, 441, Duration::from_secs(5)).unwrap();
        assert_eq!(overdue.deadline(), Duration::from_secs(5));
        p.commit(overdue, Duration::from_secs(5)).unwrap();
        let next = p.reserve(1, 441, Duration::from_secs(5)).unwrap();
        assert_eq!(next.deadline(), Duration::from_millis(5010));
        assert_eq!(p.admitted_frames(), 882);
    }
}
