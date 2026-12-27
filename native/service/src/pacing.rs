//! Audio-rate scheduling for the live helper and the qualification discard sink.
use std::time::Duration;

pub const SAMPLE_RATE: u64 = 44_100;
pub const CHANNELS: usize = 2;
pub const MAX_PACKET_FRAMES: u64 = 4_096;
pub const MAX_QUALIFICATION_FRAMES: u64 = SAMPLE_RATE * 120;
// Limit the media time a live decoder may recover after a late block or ACK.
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
    immediate: bool,
    first: bool,
}
impl Pacer {
    pub fn persistent() -> Self {
        Self {
            persistent: true,
            ..Default::default()
        }
    }
    pub fn persistent_immediate() -> Self { Self {immediate:true,..Self::persistent()} }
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
        self.first = true;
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
        let (anchor, clock_frames, deadline) = if self.immediate
            && (self.first || now.saturating_sub(projected) > MAX_CATCH_UP)
        {
            // Prime immediately on start/resume. After a long stall, send the
            // overdue block now and pace the next block from this new origin.
            (now, 0, now)
        } else if !self.immediate && (self.first || projected < now) {
            // Keep the original lead-in for the discard sink and end padding.
            (now, frames, now.checked_add(duration(frames)?).ok_or(Error::Overflow)?)
        } else {
            // A short delay needs no extra wait. Retain the original frame
            // clock so the following blocks recover the lost time.
            (self.anchor, projected_frames, projected.max(now))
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
        self.first = false;
        Ok(())
    }
    #[cfg(any(test, feature = "qualification"))]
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
    #[cfg(any(test, feature = "qualification"))]
    pub fn admitted_frames(&self) -> u64 {
        self.admitted
    }
    #[cfg(any(test, feature = "qualification"))]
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

#[cfg(any(test, feature = "qualification"))]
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
    check(late.deadline() == Duration::from_millis(40_010))?;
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
#[cfg(any(test, feature = "qualification"))]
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
#[cfg(any(test, feature = "qualification"))]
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
    // A full deadline miss creates one fresh packet wait; no old debt is emitted.
    let late = p.reserve(1, 441, Duration::from_millis(100))?;
    check(late.deadline() == Duration::from_millis(110))?;
    p.cancel(late)?;
    let retry = p.reserve(1, 441, Duration::from_millis(100))?;
    check(retry.deadline() == Duration::from_millis(110))?;
    p.commit(retry, retry.deadline())?;
    let following = p.reserve(1, 441, Duration::from_millis(110))?;
    check(following.deadline() == Duration::from_millis(120))?;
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
    check(missed.deadline() == Duration::from_millis(130041))?;
    sequence.cancel(missed)?;
    let long_retry = sequence.reserve(1, 882, Duration::from_millis(130021))?;
    check(long_retry.deadline() == Duration::from_millis(130041))?;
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
mod immediate_tests {
    use super::*;

    #[test]
    fn mixed_blocks_recover_from_recurring_decoder_delays() {
        let mut p = Pacer::persistent_immediate();
        p.start(1, Duration::ZERO).unwrap();
        let first = p.reserve(1, 1024, Duration::ZERO).unwrap();
        p.commit(first, Duration::ZERO).unwrap();
        let mut now = Duration::ZERO;
        let mut worst = Duration::ZERO;
        let mut frames = 0;
        for i in 0..1024 {
            let block = if i % 8 < 2 { 128 } else { 1024 };
            let previous = now;
            now += if i % 64 == 21 {
                Duration::from_millis(35)
            } else {
                Duration::from_micros(550)
            };
            let plan = p.reserve(1, block, now).unwrap();
            assert!(plan.deadline() >= now);
            now = plan.deadline();
            worst = worst.max(now - previous);
            p.commit(plan, now).unwrap();
            frames += block;
        }
        assert_eq!(p.admitted_frames(), frames + 1024);
        assert_eq!(now, Duration::from_nanos(frames * 1_000_000_000 / SAMPLE_RATE));
        assert_eq!(worst, Duration::from_millis(35));
    }

    #[test]
    fn a_late_ack_keeps_at_most_100_ms_of_media_time() {
        let ms = Duration::from_millis;
        for (late_ack, catch_up_blocks) in [(120, 10), (121, 0), (4000, 0)] {
            let mut p = Pacer::persistent_immediate();
            p.start(1, ms(0)).unwrap();
            let first = p.reserve(1, 441, ms(0)).unwrap();
            p.commit(first, ms(0)).unwrap();
            let on_time = p.reserve(1, 441, ms(1)).unwrap();
            assert_eq!(on_time.deadline(), ms(10));
            p.commit(on_time, ms(late_ack)).unwrap();
            let cancelled = p.reserve(1, 441, ms(late_ack)).unwrap();
            p.cancel(cancelled).unwrap();
            assert_eq!(p.admitted_frames(), 882);
            let late = p.reserve(1, 441, ms(late_ack)).unwrap();
            assert_eq!(late.deadline(), ms(late_ack));
            p.commit(late, ms(late_ack)).unwrap();
            for _ in 0..catch_up_blocks {
                let catch_up = p.reserve(1, 441, ms(late_ack)).unwrap();
                assert_eq!(catch_up.deadline(), ms(late_ack));
                p.commit(catch_up, ms(late_ack)).unwrap();
            }
            let next = p.reserve(1, 441, ms(late_ack)).unwrap();
            assert_eq!(next.deadline(), ms(late_ack + 10));
        }
    }
    #[test]
    fn first_packet_primes_once_then_tracks_audio_time_and_resume() {
        let mut p=Pacer::persistent_immediate();p.start(1,Duration::ZERO).unwrap();
        let a=p.reserve(1,441,Duration::ZERO).unwrap();assert_eq!(a.deadline(),Duration::ZERO);
        p.cancel(a).unwrap();
        let a=p.reserve(1,441,Duration::ZERO).unwrap();p.commit(a,Duration::ZERO).unwrap();
        for n in 1..100 {
            let a=p.reserve(1,441,Duration::from_millis((n-1)*10)).unwrap();
            assert_eq!(a.deadline(),Duration::from_millis(n*10));p.commit(a,a.deadline()).unwrap();
        }
        p.stop();p.start(1,Duration::from_secs(3)).unwrap();
        let a=p.reserve(1,441,Duration::from_secs(3)).unwrap();assert_eq!(a.deadline(),Duration::from_secs(3));
        p.commit(a,a.deadline()).unwrap();
        let late=p.reserve(1,441,Duration::from_secs(4)).unwrap();assert_eq!(late.deadline(),Duration::from_secs(4));
    }
}
