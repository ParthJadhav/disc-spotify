//! Pure playback ownership model. The adapter preserves native callback FIFO and stamps
//! ingress before locking this model. Commands capture that ingress fence under the same
//! model lock before enqueueing a Player command. No command acknowledgement proves audio.

const MAX_LOADS: u32 = 32;

// Pending stop and close requests are tracked by Snapshot::stop_pending
// and Snapshot::closing_requested until the player confirms the transition.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Idle,
    Loading,
    Playing,
    Paused,
    Stopped,
    Ended,
    Failed,
    Closed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    InvalidTrack,
    Closed,
    Busy,
    WrongPhase,
    NoLoad,
    NativeIdNotNew,
    NativeIdAlreadyBound,
    MissingIdentity,
    WrongTrack,
    MetadataRejected,
    InvalidOrder,
    InvalidSequence,
    CounterOverflow,
    OutputMismatch,
    SinkStopUnconfirmed,
    LoadLimit,
    #[cfg(any(test, feature = "qualification"))]
    FixtureFailure,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Observation {
    Applied,
    IgnoredStale,
    PendingOutput,
}

// Intentionally no Debug/Display: event payloads contain the private expected URI.
pub enum NativeEvent<'a> {
    Loading {
        native_id: u64,
        track: &'a str,
    },
    TrackChanged {
        track: &'a str,
        metadata_valid: bool,
    },
    Playing {
        native_id: u64,
        track: &'a str,
    },
    Paused {
        native_id: u64,
        track: &'a str,
        sink_stopped: bool,
    },
    Stopped {
        native_id: u64,
        track: &'a str,
        sink_stopped: bool,
    },
    Ended {
        native_id: u64,
        track: &'a str,
    },
    Completed {
        native_id:u64,
        track:&'a str,
        sink_stopped:bool,
    },
    Failed {
        native_id: u64,
        track: &'a str,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pending {
    Pause(u64),
    Resume(u64),
    Stop(u64),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counters {
    pub commands_accepted: u32,
    pub loads_accepted: u32,
    pub native_events: u64,
    pub stale_events: u64,
    pub pauses_confirmed: u32,
    pub resumes_confirmed: u32,
    pub stops_confirmed: u32,
    pub output_confirmations: u32,
    pub joins_confirmed: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Snapshot {
    pub phase: Phase,
    pub generation: u64,
    pub counters: Counters,
    pub load_pending: bool,
    pub control_pending: bool,
    pub pause_pending: bool,
    pub resume_pending: bool,
    pub stop_pending: bool,
    pub closing_requested: bool,
    pub native_id_bound: bool,
    pub loading_identity_confirmed: bool,
    pub metadata_confirmed: bool,
    pub playing_candidate: bool,
    pub output_qualified: bool,
    pub quiesced: bool,
}

// Intentionally no Debug/Display: the only track identity is retained in RAM.
pub struct Controller {
    phase: Phase,
    generation: u64,
    expected_track: Option<Box<str>>,
    native_id: Option<u64>,
    previous_native_id: Option<u64>,
    last_sequence: u64,
    load_pending: bool,
    pending: Option<Pending>,
    closing_requested: bool,
    loading_identity: bool,
    metadata_confirmed: bool,
    playing_candidate: bool,
    output_qualified: bool,
    quiesced: bool,
    counters: Counters,
    persistent: bool,
    restore_paused: bool,
}

impl Default for Controller {
    fn default() -> Self {
        Self::new()
    }
}

impl Controller {
    pub fn new() -> Self {
        Self {
            phase: Phase::Idle,
            generation: 0,
            expected_track: None,
            native_id: None,
            previous_native_id: None,
            last_sequence: 0,
            load_pending: false,
            pending: None,
            closing_requested: false,
            loading_identity: false,
            metadata_confirmed: false,
            playing_candidate: false,
            output_qualified: false,
            quiesced: true,
            counters: Counters::default(),
            persistent: false,restore_paused:false,
        }
    }

    pub fn persistent() -> Self {
        Self {
            persistent: true,
            ..Self::new()
        }
    }

    pub fn fresh_after(generation:u64) -> Result<Self,Error> {
        let generation=generation.checked_add(1).ok_or(Error::CounterOverflow)?;
        Ok(Self {generation,..Self::persistent()})
    }
    pub fn snapshot(&self) -> Snapshot {
        Snapshot {
            phase: self.phase,
            generation: self.generation,
            counters: self.counters,
            load_pending: self.load_pending,
            control_pending: self.pending.is_some(),
            pause_pending: matches!(self.pending, Some(Pending::Pause(_))),
            resume_pending: matches!(self.pending, Some(Pending::Resume(_))),
            stop_pending: matches!(self.pending, Some(Pending::Stop(_))),
            closing_requested: self.closing_requested,
            native_id_bound: self.native_id.is_some(),
            loading_identity_confirmed: self.loading_identity,
            metadata_confirmed: self.metadata_confirmed,
            playing_candidate: self.playing_candidate,
            output_qualified: self.output_qualified,
            quiesced: self.quiesced,
        }
    }

    fn open(&self) -> Result<(), Error> {
        if self.phase == Phase::Closed {
            Err(Error::Closed)
        } else if self.closing_requested {
            Err(Error::Busy)
        } else {
            Ok(())
        }
    }

    fn command_count(&self) -> Result<u32, Error> {
        self.counters
            .commands_accepted
            .checked_add(1)
            .ok_or(Error::CounterOverflow)
    }

    /// The caller sends Player::load only after acceptance. This neither changes phase
    /// nor proves Loading. At most 32 loads are accepted in this bounded qualification.
    pub fn request_load(&mut self, track: &str) -> Result<u64, Error> {
        self.open()?;
        if self.load_pending || self.pending.is_some() {
            return Err(Error::Busy);
        }
        if !self.quiesced || !matches!(self.phase, Phase::Idle | Phase::Stopped) {
            return Err(Error::WrongPhase);
        }
        if !canonical_track(track) {
            return Err(Error::InvalidTrack);
        }
        if !self.persistent && self.counters.loads_accepted >= MAX_LOADS {
            return Err(Error::LoadLimit);
        }
        let generation = self
            .generation
            .checked_add(1)
            .ok_or(Error::CounterOverflow)?;
        let commands = self.command_count()?;
        let loads = self
            .counters
            .loads_accepted
            .checked_add(1)
            .ok_or(Error::CounterOverflow)?;
        self.expected_track = Some(track.into());
        self.generation = generation;
        self.native_id = None;
        self.load_pending = true;self.restore_paused=false;
        self.quiesced = false;
        self.loading_identity = false;
        self.metadata_confirmed = false;
        self.playing_candidate = false;
        self.output_qualified = false;
        self.counters.commands_accepted = commands;
        self.counters.loads_accepted = loads;
        Ok(generation)
    }

    pub fn request_restore(&mut self,track:&str,paused:bool)->Result<u64,Error> {
        let generation=self.request_load(track)?;self.restore_paused=paused;Ok(generation)
    }
    /// Bind only the actual PlayRequestIdChanged notification. The first native ID may
    /// be zero. Reusing/wrapping IDs within this Player ownership epoch is refused.
    pub fn expect_native_id(&mut self, native_id: u64) -> Result<(), Error> {
        if self.phase == Phase::Closed {
            return Err(Error::Closed);
        }
        if !self.load_pending {
            return Err(Error::NoLoad);
        }
        if self.native_id.is_some() {
            return Err(Error::NativeIdAlreadyBound);
        }
        if self
            .previous_native_id
            .is_some_and(|previous| native_id <= previous)
        {
            return Err(Error::NativeIdNotNew);
        }
        self.native_id = Some(native_id);
        self.previous_native_id = Some(native_id);
        Ok(())
    }

    pub fn request_pause(&mut self, ingress_fence: u64) -> Result<(), Error> {
        self.open()?;
        if self.pending.is_some() || self.load_pending {
            return Err(Error::Busy);
        }
        if self.phase != Phase::Playing || !self.output_qualified {
            return Err(Error::WrongPhase);
        }
        self.control(Pending::Pause(ingress_fence))
    }

    pub fn request_resume(&mut self, ingress_fence: u64) -> Result<(), Error> {
        self.open()?;
        if self.pending.is_some() || self.load_pending {
            return Err(Error::Busy);
        }
        if self.phase != Phase::Paused {
            return Err(Error::WrongPhase);
        }
        self.control(Pending::Resume(ingress_fence))
    }

    pub fn request_stop(&mut self, ingress_fence: u64) -> Result<(), Error> {
        self.open()?;
        if self.pending.is_some() {
            return Err(Error::Busy);
        }
        if !self.load_pending
            && !matches!(
                self.phase,
                Phase::Loading | Phase::Playing | Phase::Paused | Phase::Ended | Phase::Failed
            )
        {
            return Err(Error::WrongPhase);
        }
        self.control(Pending::Stop(ingress_fence))
    }

    fn control(&mut self, pending: Pending) -> Result<(), Error> {
        let fence = match pending {
            Pending::Pause(fence) | Pending::Resume(fence) | Pending::Stop(fence) => fence,
        };
        if fence < self.last_sequence {
            return Err(Error::InvalidSequence);
        }
        let commands = self.command_count()?;
        self.pending = Some(pending);
        self.counters.commands_accepted = commands;
        Ok(())
    }

    /// Closing blocks future commands while the adapter retains and joins its Player.
    /// Acknowledgement does not manufacture a Closed/Stopped native confirmation.
    pub fn request_close(&mut self) -> Result<(), Error> {
        self.open()?;
        let commands = self.command_count()?;
        self.closing_requested = true;
        self.counters.commands_accepted = commands;
        Ok(())
    }

    /// Called only after the owning adapter has definitively observed Player's join.
    pub fn confirm_player_join(&mut self) -> Result<(), Error> {
        if self.phase == Phase::Closed {
            return Err(Error::Closed);
        }
        if !self.closing_requested
            && !matches!(self.phase, Phase::Ended | Phase::Failed)
            && !matches!(self.pending, Some(Pending::Stop(_)))
        {
            return Err(Error::InvalidOrder);
        }
        let Some(joins) = self.counters.joins_confirmed.checked_add(1) else {
            return self.fail(Error::CounterOverflow);
        };
        self.phase = if self.closing_requested {
            Phase::Closed
        } else {
            Phase::Stopped
        };
        self.counters.joins_confirmed = joins;
        self.quiesced = true;
        self.load_pending = false;
        self.pending = None;
        self.closing_requested = false;
        self.playing_candidate = false;
        self.output_qualified = false;
        Ok(())
    }

    /// Native Playing is only a candidate. The adapter independently confirms successful
    /// sink start and accepted PCM for this exact generation; no samples enter the model.
    pub fn observe_output(
        &mut self,
        generation: u64,
        sink_started: bool,
        current_pcm: bool,
    ) -> Result<Observation, Error> {
        if self.phase == Phase::Closed {
            return Err(Error::Closed);
        }
        if generation < self.generation {
            return self.stale();
        }
        if generation != self.generation {
            return self.fail(Error::OutputMismatch);
        }
        if self.closing_requested
            || matches!(self.pending, Some(Pending::Pause(_) | Pending::Stop(_)))
        {
            return Ok(Observation::PendingOutput);
        }
        if self.phase == Phase::Playing && self.output_qualified {
            // Subsequent packets retain the established proof without counting another
            // transition or acknowledging an in-flight pause/stop/close.
            return Ok(if self.closing_requested || self.pending.is_some() {
                Observation::PendingOutput
            } else {
                Observation::Applied
            });
        }
        if !self.playing_candidate || !self.loading_identity || !self.metadata_confirmed {
            return self.fail(Error::InvalidOrder);
        }
        if !sink_started || !current_pcm {
            return Ok(Observation::PendingOutput);
        }
        let Some(confirmations) = self.counters.output_confirmations.checked_add(1) else {
            return self.fail(Error::CounterOverflow);
        };
        let resumed = matches!(self.pending, Some(Pending::Resume(_)));
        let resumes = if resumed {
            let Some(resumes) = self.counters.resumes_confirmed.checked_add(1) else {
                return self.fail(Error::CounterOverflow);
            };
            resumes
        } else {
            self.counters.resumes_confirmed
        };
        self.phase = Phase::Playing;
        self.load_pending = false;
        self.playing_candidate = false;
        self.output_qualified = true;
        self.pending = None;
        self.counters.output_confirmations = confirmations;
        self.counters.resumes_confirmed = resumes;
        Ok(Observation::Applied)
    }

    pub fn observe(&mut self, sequence: u64, event: NativeEvent<'_>) -> Result<Observation, Error> {
        if self.phase == Phase::Closed {
            return Err(Error::Closed);
        }
        if sequence == 0 {
            return self.fail(Error::InvalidSequence);
        }
        if sequence <= self.last_sequence {
            return self.stale();
        }
        let Some(events) = self.counters.native_events.checked_add(1) else {
            return self.fail(Error::CounterOverflow);
        };
        self.last_sequence = sequence;
        self.counters.native_events = events;
        let (native_id, track) = match &event {
            NativeEvent::Loading { native_id, track }
            | NativeEvent::Playing { native_id, track }
            | NativeEvent::Paused {
                native_id, track, ..
            }
            | NativeEvent::Stopped {
                native_id, track, ..
            }
            | NativeEvent::Completed { native_id, track, .. }
            | NativeEvent::Ended { native_id, track }
            | NativeEvent::Failed { native_id, track } => (Some(*native_id), *track),
            NativeEvent::TrackChanged { track, .. } => (None, *track),
        };
        if let Some(id) = native_id {
            match self.native_id {
                Some(current) if id < current => return self.stale(),
                Some(current) if id > current => return self.fail(Error::MissingIdentity),
                None if self
                    .previous_native_id
                    .is_some_and(|previous| id <= previous) =>
                {
                    return self.stale();
                }
                None => return self.fail(Error::MissingIdentity),
                _ => {}
            }
        }
        if self.expected_track.as_deref() != Some(track) {
            return self.fail(Error::WrongTrack);
        }
        if self.pending.is_some_and(|pending| {
            sequence
                <= match pending {
                    Pending::Pause(fence) | Pending::Resume(fence) | Pending::Stop(fence) => fence,
                }
        }) {
            // A terminal callback can be stamped before a control wins the model
            // lock. Genuine terminal quiescence may settle Pause/Stop regardless
            // of which caused it, but cannot acknowledge an ordinary control or
            // certify natural completion. Identity and sequence checks above
            // still reject old IDs, wrong tracks and replayed callbacks.
            let terminal_quiescence=matches!(&event,NativeEvent::Completed {sink_stopped:true,..})
                && matches!(self.pending,Some(Pending::Pause(_)|Pending::Stop(_)));
            if !terminal_quiescence {return self.stale();}
        }
        if matches!(self.pending, Some(Pending::Stop(_))) {
            match &event {
                NativeEvent::TrackChanged {
                    metadata_valid: false,
                    ..
                } => return self.fail(Error::MetadataRejected),
                NativeEvent::Loading { .. }
                | NativeEvent::TrackChanged { .. }
                | NativeEvent::Playing { .. } => {
                    // A queued stop can race completion of a load. These events cannot
                    // establish output or consume the stop; only Stopped/join quiesces it.
                    return self.stale();
                }
                _ => {}
            }
        }
        match event {
            NativeEvent::Loading { .. } => {
                if !self.load_pending
                    || self.loading_identity
                    || !matches!(self.phase, Phase::Idle | Phase::Stopped)
                {
                    return self.fail(Error::InvalidOrder);
                }
                self.loading_identity = true;
                self.phase = Phase::Loading;
            }
            NativeEvent::TrackChanged { metadata_valid, .. } => {
                if self.phase != Phase::Loading
                    || !self.loading_identity
                    || self.metadata_confirmed
                    || self.native_id.is_none()
                {
                    return self.fail(Error::InvalidOrder);
                }
                if !metadata_valid {
                    return self.fail(Error::MetadataRejected);
                }
                self.metadata_confirmed = true;
            }
            NativeEvent::Playing { .. } => {
                if self.restore_paused {return self.fail(Error::InvalidOrder);}
                if !self.loading_identity || !self.metadata_confirmed {
                    return self.fail(Error::InvalidOrder);
                }
                if self.phase == Phase::Playing {
                    // Position updates cannot acknowledge a pending pause/stop.
                    return Ok(Observation::Applied);
                }
                if self.phase == Phase::Paused && !matches!(self.pending, Some(Pending::Resume(_)))
                {
                    return self.fail(Error::InvalidOrder);
                }
                if !matches!(self.phase, Phase::Loading | Phase::Paused) {
                    return self.fail(Error::InvalidOrder);
                }
                self.playing_candidate = true;
                self.output_qualified = false;
                return Ok(Observation::PendingOutput);
            }
            NativeEvent::Paused { sink_stopped, .. } => {
                if self.restore_paused && self.phase==Phase::Loading && self.load_pending
                    && self.loading_identity && self.metadata_confirmed && sink_stopped {
                    self.restore_paused=false;self.phase=Phase::Paused;self.load_pending=false;
                    self.quiesced=false;return Ok(Observation::Applied);
                }
                if !matches!(self.pending, Some(Pending::Pause(_))) || self.phase != Phase::Playing
                {
                    return self.fail(Error::InvalidOrder);
                }
                if !sink_stopped {
                    return self.fail(Error::SinkStopUnconfirmed);
                }
                let Some(pauses) = self.counters.pauses_confirmed.checked_add(1) else {
                    return self.fail(Error::CounterOverflow);
                };
                self.phase = Phase::Paused;
                self.pending = None;
                self.output_qualified = false;
                self.playing_candidate = false;
                self.counters.pauses_confirmed = pauses;
            }
            NativeEvent::Stopped { sink_stopped, .. } => {
                if !sink_stopped {
                    return self.fail(Error::SinkStopUnconfirmed);
                }
                if !self.load_pending
                    && !matches!(
                        self.phase,
                        Phase::Loading
                            | Phase::Playing
                            | Phase::Paused
                            | Phase::Ended
                            | Phase::Failed
                    )
                {
                    return self.fail(Error::InvalidOrder);
                }
                let Some(stops) = self.counters.stops_confirmed.checked_add(1) else {
                    return self.fail(Error::CounterOverflow);
                };
                self.phase = Phase::Stopped;
                self.pending = None;
                self.load_pending = false;
                self.quiesced = true;
                self.playing_candidate = false;
                self.output_qualified = false;
                self.counters.stops_confirmed = stops;
            }
            NativeEvent::Completed {sink_stopped,..} => {
                if !sink_stopped {return self.fail(Error::SinkStopUnconfirmed);}
                if self.phase!=Phase::Playing && !(self.phase==Phase::Loading&&self.playing_candidate)
                    && !matches!(self.pending,Some(Pending::Stop(_))) {return self.fail(Error::InvalidOrder);}
                if matches!(self.pending,Some(Pending::Stop(_))) {
                    // The queued native Stop still owns its fenced callback.
                    self.phase=Phase::Ended;
                    self.load_pending=false;self.playing_candidate=false;self.output_qualified=false;
                } else {
                    let Some(stops)=self.counters.stops_confirmed.checked_add(1) else {return self.fail(Error::CounterOverflow);};
                    self.phase=Phase::Stopped;self.quiesced=true;self.load_pending=false;self.pending=None;
                    self.playing_candidate=false;self.output_qualified=false;self.counters.stops_confirmed=stops;
                }
            }
            NativeEvent::Ended { .. } => {
                if self.phase != Phase::Playing
                    && !(self.phase == Phase::Loading && self.playing_candidate)
                    && !matches!(self.pending, Some(Pending::Stop(_)))
                {
                    return self.fail(Error::InvalidOrder);
                }
                self.phase = Phase::Ended;
                if !matches!(self.pending, Some(Pending::Stop(_))) {
                    self.pending = None;
                }
                self.load_pending = false;
                self.playing_candidate = false;
                self.output_qualified = false;
            }
            NativeEvent::Failed { .. } => {
                if self.quiesced {
                    return self.fail(Error::InvalidOrder);
                }
                self.phase = Phase::Failed;
                if !matches!(self.pending, Some(Pending::Stop(_))) {
                    self.pending = None;
                }
                self.load_pending = false;
                self.playing_candidate = false;
                self.output_qualified = false;
            }
        }
        Ok(Observation::Applied)
    }

    fn stale(&mut self) -> Result<Observation, Error> {
        let Some(stale) = self.counters.stale_events.checked_add(1) else {
            return self.fail(Error::CounterOverflow);
        };
        self.counters.stale_events = stale;
        Ok(Observation::IgnoredStale)
    }

    fn fail<T>(&mut self, error: Error) -> Result<T, Error> {
        self.phase = Phase::Failed;
        self.load_pending = false;
        self.pending = None;
        self.quiesced = false;
        self.playing_candidate = false;
        self.output_qualified = false;
        Err(error)
    }
}

fn canonical_track(track: &str) -> bool {
    if track.len() != 36 || !track.starts_with("spotify:track:") {
        return false;
    }
    let mut value = 0u128;
    for byte in track.as_bytes()[14..].iter().copied() {
        let digit = match byte {
            b'0'..=b'9' => byte - b'0',
            b'a'..=b'z' => byte - b'a' + 10,
            b'A'..=b'Z' => byte - b'A' + 36,
            _ => return false,
        };
        let Some(next) = value
            .checked_mul(62)
            .and_then(|v| v.checked_add(digit.into()))
        else {
            return false;
        };
        value = next;
    }
    value != 0
}

/// Pure fixtures exercise the actual model and never create a Session, Player or sink.
#[cfg(any(test, feature = "qualification"))]
pub fn fixture_checks() -> Result<u32, Error> {
    const A: &str = "spotify:track:14XWXWv5FoCbFzLksawpEe";
    const B: &str = "spotify:track:4cOdK2wGLETKBW3PvgPWqT";
    let mut checks = 0u32;
    let mut check = |passed: bool| -> Result<(), Error> {
        if !passed {
            return Err(Error::FixtureFailure);
        }
        checks = checks.checked_add(1).ok_or(Error::CounterOverflow)?;
        Ok(())
    };
    fn playing(track: &str) -> Result<Controller, Error> {
        let mut model = Controller::new();
        model.request_load(track)?;
        model.expect_native_id(0)?;
        model.observe(
            1,
            NativeEvent::Loading {
                native_id: 0,
                track,
            },
        )?;
        model.observe(
            2,
            NativeEvent::TrackChanged {
                track,
                metadata_valid: true,
            },
        )?;
        model.observe(
            3,
            NativeEvent::Playing {
                native_id: 0,
                track,
            },
        )?;
        model.observe_output(1, true, true)?;
        Ok(model)
    }
    check(canonical_track(A) && canonical_track(B))?;
    for invalid in [
        "",
        "spotify:track:0000000000000000000000",
        "spotify:track:ZZZZZZZZZZZZZZZZZZZZZZ",
        "spotify:track:14XWXWv5FoCbFzLksawpEe?",
    ] {
        check(!canonical_track(invalid))?;
        check(Controller::new().request_load(invalid) == Err(Error::InvalidTrack))?;
    }
    let mut m = Controller::new();
    let generation = m.request_load(A)?;
    check(generation == 1 && m.snapshot().phase == Phase::Idle && m.snapshot().load_pending)?;
    check(m.request_load(B) == Err(Error::Busy))?;
    m.expect_native_id(0)?;
    check(m.expect_native_id(1) == Err(Error::NativeIdAlreadyBound))?;
    m.observe(
        1,
        NativeEvent::Loading {
            native_id: 0,
            track: A,
        },
    )?;
    check(m.snapshot().phase == Phase::Loading && !m.snapshot().output_qualified)?;
    m.observe(
        2,
        NativeEvent::TrackChanged {
            track: A,
            metadata_valid: true,
        },
    )?;
    check(
        m.observe(
            3,
            NativeEvent::Playing {
                native_id: 0,
                track: A,
            },
        )? == Observation::PendingOutput,
    )?;
    check(m.snapshot().phase == Phase::Loading && m.snapshot().playing_candidate)?;
    check(m.observe_output(generation, false, true)? == Observation::PendingOutput)?;
    check(m.observe_output(generation, true, false)? == Observation::PendingOutput)?;
    m.observe_output(generation, true, true)?;
    check(m.snapshot().phase == Phase::Playing && m.snapshot().output_qualified)?;
    check(
        m.observe_output(generation, true, true)? == Observation::Applied
            && m.snapshot().counters.output_confirmations == 1,
    )?;
    check(m.request_load(B) == Err(Error::WrongPhase))?;
    m.request_pause(4)?;
    check(m.snapshot().phase == Phase::Playing && m.snapshot().pause_pending)?;
    check(
        m.observe_output(generation, true, true)? == Observation::PendingOutput
            && m.snapshot().pause_pending,
    )?;
    check(m.request_resume(4) == Err(Error::Busy))?;
    check(m.request_pause(4) == Err(Error::Busy))?;
    check(
        m.observe(
            4,
            NativeEvent::Playing {
                native_id: 0,
                track: A,
            },
        )? == Observation::IgnoredStale,
    )?;
    m.observe(
        5,
        NativeEvent::Paused {
            native_id: 0,
            track: A,
            sink_stopped: true,
        },
    )?;
    check(m.snapshot().phase == Phase::Paused && !m.snapshot().output_qualified)?;
    m.request_resume(7)?;
    check(m.snapshot().phase == Phase::Paused && m.snapshot().resume_pending)?;
    check(
        m.observe(
            6,
            NativeEvent::Playing {
                native_id: 0,
                track: A,
            },
        )? == Observation::IgnoredStale,
    )?;
    check(
        m.observe(
            7,
            NativeEvent::Playing {
                native_id: 0,
                track: A,
            },
        )? == Observation::IgnoredStale,
    )?;
    check(m.snapshot().phase == Phase::Paused && !m.snapshot().playing_candidate)?;
    m.observe(
        8,
        NativeEvent::Playing {
            native_id: 0,
            track: A,
        },
    )?;
    check(m.snapshot().phase == Phase::Paused && m.snapshot().playing_candidate)?;
    m.observe_output(generation, true, true)?;
    check(m.snapshot().phase == Phase::Playing && m.snapshot().counters.resumes_confirmed == 1)?;
    m.request_stop(8)?;
    check(m.snapshot().phase == Phase::Playing && m.snapshot().stop_pending)?;
    check(
        m.observe_output(generation, true, true)? == Observation::PendingOutput
            && m.snapshot().stop_pending,
    )?;
    check(m.request_load(B) == Err(Error::Busy))?;
    m.observe(
        9,
        NativeEvent::Stopped {
            native_id: 0,
            track: A,
            sink_stopped: true,
        },
    )?;
    check(
        m.snapshot().phase == Phase::Stopped
            && m.snapshot().quiesced
            && !m.snapshot().output_qualified,
    )?;
    let generation2 = m.request_load(B)?;
    check(generation2 == 2 && m.snapshot().phase == Phase::Stopped)?;
    check(m.expect_native_id(0) == Err(Error::NativeIdNotNew))?;
    m.expect_native_id(1)?;
    check(
        m.observe(
            10,
            NativeEvent::Playing {
                native_id: 0,
                track: A,
            },
        )? == Observation::IgnoredStale,
    )?;
    check(m.snapshot().phase == Phase::Stopped && !m.snapshot().loading_identity_confirmed)?;
    m.observe(
        11,
        NativeEvent::Loading {
            native_id: 1,
            track: B,
        },
    )?;
    check(m.observe_output(generation, true, true)? == Observation::IgnoredStale)?;
    check(m.snapshot().phase == Phase::Loading)?;
    m.request_stop(11)?;
    m.observe(
        12,
        NativeEvent::Stopped {
            native_id: 1,
            track: B,
            sink_stopped: true,
        },
    )?;
    check(m.snapshot().phase == Phase::Stopped)?;
    for event in [
        NativeEvent::Playing {
            native_id: 0,
            track: A,
        },
        NativeEvent::TrackChanged {
            track: A,
            metadata_valid: true,
        },
    ] {
        let mut m = Controller::new();
        m.request_load(A)?;
        m.expect_native_id(0)?;
        check(m.observe(1, event) == Err(Error::InvalidOrder))?;
        check(m.snapshot().phase == Phase::Failed && m.request_load(B) == Err(Error::WrongPhase))?;
    }
    let mut m = Controller::new();
    m.request_load(A)?;
    m.expect_native_id(0)?;
    check(
        m.observe(
            1,
            NativeEvent::Loading {
                native_id: 0,
                track: B,
            },
        ) == Err(Error::WrongTrack),
    )?;
    let mut m = Controller::new();
    m.request_load(A)?;
    m.expect_native_id(0)?;
    m.observe(
        1,
        NativeEvent::Loading {
            native_id: 0,
            track: A,
        },
    )?;
    check(
        m.observe(
            2,
            NativeEvent::TrackChanged {
                track: A,
                metadata_valid: false,
            },
        ) == Err(Error::MetadataRejected),
    )?;
    let mut m = playing(A)?;
    check(
        m.observe(
            4,
            NativeEvent::Playing {
                native_id: 0,
                track: B,
            },
        ) == Err(Error::WrongTrack),
    )?;
    let mut m = playing(A)?;
    check(
        m.observe(
            2,
            NativeEvent::Stopped {
                native_id: 0,
                track: A,
                sink_stopped: true,
            },
        )? == Observation::IgnoredStale,
    )?;
    check(m.snapshot().phase == Phase::Playing)?;
    m.observe(
        4,
        NativeEvent::Ended {
            native_id: 0,
            track: A,
        },
    )?;
    check(
        m.snapshot().phase == Phase::Ended
            && !m.snapshot().quiesced
            && !m.snapshot().output_qualified,
    )?;
    check(m.request_load(B) == Err(Error::WrongPhase))?;
    m.request_stop(4)?;
    m.observe(
        5,
        NativeEvent::Stopped {
            native_id: 0,
            track: A,
            sink_stopped: true,
        },
    )?;
    check(m.request_load(B)? == 2)?;
    let mut m = playing(A)?;
    m.observe(
        4,
        NativeEvent::Failed {
            native_id: 0,
            track: A,
        },
    )?;
    check(m.request_load(B) == Err(Error::WrongPhase))?;
    m.confirm_player_join()?;
    check(m.snapshot().phase == Phase::Stopped && m.snapshot().quiesced)?;
    let mut m = playing(A)?;
    m.request_pause(3)?;
    check(
        m.observe(
            4,
            NativeEvent::Paused {
                native_id: 0,
                track: A,
                sink_stopped: false,
            },
        ) == Err(Error::SinkStopUnconfirmed),
    )?;
    let mut m = playing(A)?;
    m.request_stop(3)?;
    check(
        m.observe(
            4,
            NativeEvent::Stopped {
                native_id: 0,
                track: A,
                sink_stopped: false,
            },
        ) == Err(Error::SinkStopUnconfirmed),
    )?;
    let mut m = playing(A)?;
    m.request_close()?;
    check(m.snapshot().phase == Phase::Playing && m.snapshot().closing_requested)?;
    check(m.request_pause(3) == Err(Error::Busy) && m.request_load(B) == Err(Error::Busy))?;
    m.confirm_player_join()?;
    check(m.snapshot().phase == Phase::Closed && m.snapshot().quiesced)?;
    check(
        m.request_load(A) == Err(Error::Closed)
            && m.request_stop(9) == Err(Error::Closed)
            && m.request_pause(9) == Err(Error::Closed)
            && m.request_resume(9) == Err(Error::Closed)
            && m.request_close() == Err(Error::Closed)
            && m.expect_native_id(99) == Err(Error::Closed)
            && m.confirm_player_join() == Err(Error::Closed)
            && m.observe_output(1, true, true) == Err(Error::Closed)
            && m.observe(
                99,
                NativeEvent::Playing {
                    native_id: 0,
                    track: A,
                },
            ) == Err(Error::Closed),
    )?;
    let mut m = Controller::new();
    m.generation = u64::MAX;
    check(m.request_load(A) == Err(Error::CounterOverflow) && m.snapshot().phase == Phase::Idle)?;
    let mut m = Controller::new();
    m.counters.commands_accepted = u32::MAX;
    check(m.request_load(A) == Err(Error::CounterOverflow) && m.snapshot().generation == 0)?;
    let mut m = Controller::new();
    m.counters.loads_accepted = MAX_LOADS;
    check(m.request_load(A) == Err(Error::LoadLimit))?;
    let mut m = playing(A)?;
    m.counters.native_events = u64::MAX;
    check(
        m.observe(
            4,
            NativeEvent::Playing {
                native_id: 0,
                track: A,
            },
        ) == Err(Error::CounterOverflow)
            && m.snapshot().phase == Phase::Failed
            && !m.snapshot().output_qualified,
    )?;
    let mut m = playing(A)?;
    m.counters.stale_events = u64::MAX;
    check(
        m.observe(
            1,
            NativeEvent::Playing {
                native_id: 0,
                track: A,
            },
        ) == Err(Error::CounterOverflow)
            && m.snapshot().phase == Phase::Failed,
    )?;
    let mut m = playing(A)?;
    check(m.request_pause(2) == Err(Error::InvalidSequence))?;
    let mut m = Controller::new();
    m.request_load(A)?;
    m.expect_native_id(0)?;
    m.request_stop(0)?;
    m.observe(
        1,
        NativeEvent::Stopped {
            native_id: 0,
            track: A,
            sink_stopped: true,
        },
    )?;
    check(m.snapshot().phase == Phase::Stopped && !m.snapshot().load_pending)?;
    let mut m = Controller::new();
    m.request_load(A)?;
    m.expect_native_id(0)?;
    m.request_stop(1)?;
    check(
        m.observe(
            1,
            NativeEvent::Loading {
                native_id: 0,
                track: A,
            },
        )? == Observation::IgnoredStale,
    )?;
    check(
        m.observe(
            2,
            NativeEvent::TrackChanged {
                track: A,
                metadata_valid: true,
            },
        )? == Observation::IgnoredStale,
    )?;
    check(
        m.observe(
            3,
            NativeEvent::Playing {
                native_id: 0,
                track: A,
            },
        )? == Observation::IgnoredStale,
    )?;
    check(
        m.snapshot().stop_pending
            && !m.snapshot().playing_candidate
            && !m.snapshot().output_qualified,
    )?;
    check(
        m.observe_output(1, true, true)? == Observation::PendingOutput && m.snapshot().stop_pending,
    )?;
    m.observe(
        4,
        NativeEvent::Stopped {
            native_id: 0,
            track: A,
            sink_stopped: true,
        },
    )?;
    check(m.snapshot().phase == Phase::Stopped && m.snapshot().quiesced)?;
    for event in [
        NativeEvent::Ended {
            native_id: 0,
            track: A,
        },
        NativeEvent::Failed {
            native_id: 0,
            track: A,
        },
    ] {
        let mut m = playing(A)?;
        m.request_stop(3)?;
        m.observe(4, event)?;
        check(
            m.snapshot().stop_pending && !m.snapshot().quiesced && !m.snapshot().output_qualified,
        )?;
        m.observe(
            5,
            NativeEvent::Stopped {
                native_id: 0,
                track: A,
                sink_stopped: true,
            },
        )?;
        check(m.snapshot().phase == Phase::Stopped && m.snapshot().quiesced)?;
    }
    let mut m = playing(A)?;
    check(m.confirm_player_join() == Err(Error::InvalidOrder))?;
    check(
        m.observe(
            4,
            NativeEvent::Playing {
                native_id: 1,
                track: A,
            },
        ) == Err(Error::MissingIdentity),
    )?;
    let mut m = Controller::new();
    m.request_load(A)?;
    check(
        m.observe(
            1,
            NativeEvent::Loading {
                native_id: 0,
                track: A,
            },
        ) == Err(Error::MissingIdentity),
    )?;
    let mut m = playing(A)?;
    check(
        m.observe(
            0,
            NativeEvent::Playing {
                native_id: 0,
                track: A,
            },
        ) == Err(Error::InvalidSequence),
    )?;
    let mut m = playing(A)?;
    m.request_pause(3)?;
    m.observe(
        4,
        NativeEvent::Paused {
            native_id: 0,
            track: A,
            sink_stopped: true,
        },
    )?;
    check(
        m.observe(
            5,
            NativeEvent::Playing {
                native_id: 0,
                track: A,
            },
        ) == Err(Error::InvalidOrder),
    )?;
    let mut m = playing(A)?;
    check(
        m.observe(
            4,
            NativeEvent::TrackChanged {
                track: A,
                metadata_valid: true,
            },
        ) == Err(Error::InvalidOrder),
    )?;
    let mut m = playing(A)?;
    check(
        m.observe_output(2, true, true) == Err(Error::OutputMismatch)
            && m.snapshot().phase == Phase::Failed,
    )?;
    let mut m = playing(A)?;
    m.request_close()?;
    check(
        m.observe_output(1, true, true)? == Observation::PendingOutput
            && m.snapshot().closing_requested,
    )?;
    let mut m = playing(A)?;
    m.request_pause(3)?;
    m.counters.pauses_confirmed = u32::MAX;
    check(
        m.observe(
            4,
            NativeEvent::Paused {
                native_id: 0,
                track: A,
                sink_stopped: true,
            },
        ) == Err(Error::CounterOverflow)
            && m.snapshot().phase == Phase::Failed,
    )?;
    let mut m = playing(A)?;
    m.request_stop(3)?;
    m.counters.stops_confirmed = u32::MAX;
    check(
        m.observe(
            4,
            NativeEvent::Stopped {
                native_id: 0,
                track: A,
                sink_stopped: true,
            },
        ) == Err(Error::CounterOverflow),
    )?;
    let mut m = playing(A)?;
    m.request_close()?;
    m.counters.joins_confirmed = u32::MAX;
    check(
        m.confirm_player_join() == Err(Error::CounterOverflow)
            && m.snapshot().phase == Phase::Failed,
    )?;
    let mut m = playing(A)?;
    m.request_pause(3)?;
    m.observe(
        4,
        NativeEvent::Paused {
            native_id: 0,
            track: A,
            sink_stopped: true,
        },
    )?;
    m.request_resume(4)?;
    m.observe(
        5,
        NativeEvent::Playing {
            native_id: 0,
            track: A,
        },
    )?;
    m.counters.resumes_confirmed = u32::MAX;
    check(m.observe_output(1, true, true) == Err(Error::CounterOverflow))?;
    let mut m = Controller::new();
    m.request_load(A)?;
    m.expect_native_id(0)?;
    m.observe(
        1,
        NativeEvent::Loading {
            native_id: 0,
            track: A,
        },
    )?;
    m.observe(
        2,
        NativeEvent::TrackChanged {
            track: A,
            metadata_valid: true,
        },
    )?;
    m.observe(
        3,
        NativeEvent::Playing {
            native_id: 0,
            track: A,
        },
    )?;
    m.counters.output_confirmations = u32::MAX;
    check(m.observe_output(1, true, true) == Err(Error::CounterOverflow))?;
    let mut m = Controller::new();
    for id in 0..u64::from(MAX_LOADS) {
        check(m.request_load(A)? == id + 1)?;
        m.expect_native_id(id)?;
        m.request_stop(id)?;
        m.observe(
            id + 1,
            NativeEvent::Stopped {
                native_id: id,
                track: A,
                sink_stopped: true,
            },
        )?;
    }
    check(m.request_load(A) == Err(Error::LoadLimit) && m.snapshot().phase == Phase::Stopped)?;
    drop(check);
    Ok(checks)
}

/// Persistent service accepts more than 32 loads; qualification constructor stays bounded.
#[cfg(any(test, feature = "qualification"))]
pub fn persistent_fixture_checks()->Result<u32,Error> {
    const TRACK:&str="spotify:track:14XWXWv5FoCbFzLksawpEe";
    let mut model=Controller::persistent();
    for id in 0..40 {
        if model.request_load(TRACK)?!=id+1 {return Err(Error::FixtureFailure);}
        model.expect_native_id(id)?;model.request_stop(id)?;
        model.observe(id+1,NativeEvent::Stopped {native_id:id,track:TRACK,sink_stopped:true})?;
    }
    if model.snapshot().phase!=Phase::Stopped || model.counters.loads_accepted!=40 {return Err(Error::FixtureFailure);}
    model.counters.loads_accepted=u32::MAX;
    if model.request_load(TRACK)!=Err(Error::CounterOverflow) {return Err(Error::FixtureFailure);}
    Ok(42)
}

#[test]
fn invalid_and_overflowing_loads_leave_ownership_intact() {
    let mut controller = Controller::fresh_after(u64::MAX - 1).unwrap();
    let before = controller.snapshot();
    assert_eq!(controller.request_load("spotify:track:0000000000000000000000"), Err(Error::InvalidTrack));
    assert_eq!(controller.request_load("spotify:track:0000000000000000000001"), Err(Error::CounterOverflow));
    assert_eq!(controller.snapshot(), before);
}
