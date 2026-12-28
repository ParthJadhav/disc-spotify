//! Generated-only linked scalar checks and production-profile packing timing.
use librespot_playback::{convert::Converter, dither::Ditherer};
use serde::Serialize;
use std::{hint::black_box, time::{Duration, Instant}};
const COMPARISONS: u64 = 475_286;
const FRACTION: u64 = (1u64 << 52) - 1;
const CORPUS: usize = 4096;
const PASSES: usize = 32;
const ROUNDS: usize = 8;
struct Clock { start: Instant, last: Instant }
impl Clock {
    fn new() -> Self { let start=Instant::now(); Self{start,last:start} }
    fn check(&mut self) -> Result<(),()> {
        let now=Instant::now();
        let elapsed=now.checked_duration_since(self.start).ok_or(())?;
        now.checked_duration_since(self.last).ok_or(())?;
        self.last=now;
        if elapsed>=Duration::from_secs(45) {Err(())} else {Ok(())}
    }
}
fn synthetic(state: &mut u64) -> u64 {
    *state=state.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407); *state
}
struct FixedDither { index: usize }
impl Ditherer for FixedDither {
    fn new() -> Self {Self{index:0}}
    fn name(&self) -> &'static str {"generated_fixed"}
    fn noise(&mut self) -> f64 {
        let value=[-0.5,0.5,0.0,0.25,-0.25,0.75,-0.75][self.index%7];
        self.index+=1; value
    }
}
fn dither() -> Box<dyn Ditherer> {Box::new(FixedDither::new())}
#[derive(Serialize)]
pub struct FixtureProof {
    comparisons: u64, mismatches: u64, dither_comparisons: u64,
    sink_cases: u32, sink_checks: u32, sink_compared_bytes: u64,
    sink_admitted_samples: u64, elapsed_ms: u64,
}
pub fn checks() -> Result<FixtureProof,()> {
    let mut clock=Clock::new();
    let mut reference=Converter::new(None); let mut candidate=Converter::new(None);
    let mut comparisons=0u64; let mut mismatches=0u64;
    {
        let mut compare=|sample:f64|->Result<(),()> {
            let a=reference.scale(black_box(sample),0) as i16;
            let b=candidate.to_s16(black_box(sample));
            comparisons+=1; mismatches+=u64::from(a!=b);
            if comparisons%1024==0 {clock.check()?;} Ok(())
        };
        for integer in -32_769i32..=32_768 {
            let tie=(integer as f64+0.5)/32768.0;
            for sample in [tie.next_down(),tie,tie.next_up()] {compare(sample)?;}
        }
        for exponent in 0u64..2048 {
            for sign in [0u64,1u64<<63] {
                for fraction in [0,1,2,(1u64<<51)-1,1u64<<51,FRACTION-1,FRACTION] {
                    compare(f64::from_bits(sign|(exponent<<52)|fraction))?;
                }
            }
        }
        let mut state=0x4d49_5053_534f_4654;
        for _ in 0..250_000 {compare(f64::from_bits(synthetic(&mut state)))?;}
    }
    if comparisons!=COMPARISONS || mismatches!=0 {return Err(());}
    let mut reference=Converter::new(Some(dither)); let mut candidate=Converter::new(Some(dither));
    // Independent identical generators: fallback must consume exactly one noise value.
    for index in 0..4096 {
        let sample=(((index*17)%131_073) as i32-65_536) as f64/65_536.0;
        if reference.scale(sample,0) as i16!=candidate.to_s16(sample) {return Err(());}
    }
    clock.check()?;
    let (sink_checks,sink_compared_bytes,sink_admitted_samples)=
        crate::native_player::pcm_conversion_sink_checks().map_err(|_|())?;
    clock.check()?;
    let elapsed_ms=u64::try_from(clock.last.checked_duration_since(clock.start).ok_or(())?.as_millis()).map_err(|_|())?;
    Ok(FixtureProof{comparisons,mismatches,dither_comparisons:4096,sink_cases:4,
        sink_checks,sink_compared_bytes,sink_admitted_samples,elapsed_ms})
}
// Same packet framing, byte consumption and nonzero counting in both kernels.
// No pacing/transport timing is included; those are independently exercised above.
fn pack<const FAST:bool>(samples:&[f64;CORPUS],converter:&mut Converter,
    bytes:&mut [u8;crate::audio_transport::PCM_BYTES])->(u64,u64) {
    let mut checksum=0u64; let mut nonzero=0u64;
    for chunk in samples.chunks(crate::audio_transport::PCM_BYTES/2) {
        for (sample,encoded) in chunk.iter().zip(bytes.chunks_exact_mut(2)) {
            let sample=black_box(*sample);
            let value=if FAST {converter.to_s16(sample)} else {converter.scale(sample,0) as i16};
            nonzero+=u64::from(value!=0); encoded.copy_from_slice(&value.to_le_bytes());
        }
        for byte in black_box(&bytes[..chunk.len()*2]) {checksum=checksum.wrapping_add(*byte as u64);}
    }
    (black_box(checksum),black_box(nonzero))
}
fn measure<const FAST:bool>(samples:&[f64;CORPUS],clock:&mut Clock)->Result<(u64,u64,u64),()> {
    let mut converter=Converter::new(None); let mut checksum=0u64; let mut nonzero=0u64;
    let mut bytes=[0u8;crate::audio_transport::PCM_BYTES];
    black_box(&mut bytes); // Initialization is consumed before the measured interval.
    clock.check()?; let began=Instant::now();
    for _ in 0..PASSES {
        clock.check()?;
        let (c,n)=pack::<FAST>(black_box(samples),black_box(&mut converter),black_box(&mut bytes));
        checksum=checksum.wrapping_add(c); nonzero+=n;
    }
    let ended=Instant::now(); clock.check()?;
    let ns=u64::try_from(ended.checked_duration_since(began).ok_or(())?.as_nanos()).map_err(|_|())?;
    if ns==0 {return Err(());} Ok((ns,black_box(checksum),black_box(nonzero)))
}
#[derive(Serialize)]
pub struct TimingProof {
    rounds_completed: usize, samples_per_pass: usize, passes_per_round: usize,
    conversions_per_implementation: usize, reference_ns:[u64;ROUNDS],candidate_ns:[u64;ROUNDS],
    checksum_per_round:u64,nonzero_per_round:u64,elapsed_ms:u64,
}
pub fn timing()->Result<TimingProof,()> {
    let mut clock=Clock::new(); let mut samples=[0.0;CORPUS]; let mut state=0x5349_5831_3642_454e;
    for sample in &mut samples {
        let quantized=((synthetic(&mut state)>>32) as u32%131_073) as i32-65_536;
        *sample=quantized as f64/65_536.0;
    }
    let mut reference=Converter::new(None); let mut candidate=Converter::new(None);
    let mut bytes=[0u8;crate::audio_transport::PCM_BYTES];
    let expected=pack::<false>(&samples,&mut reference,&mut bytes);
    if pack::<true>(&samples,&mut candidate,&mut bytes)!=expected {return Err(());}
    let mut reference_ns=[0;ROUNDS]; let mut candidate_ns=[0;ROUNDS];
    for round in 0..ROUNDS {
        let (a,b)=if round%2==0 {(measure::<false>(&samples,&mut clock)?,measure::<true>(&samples,&mut clock)?)}
            else {let b=measure::<true>(&samples,&mut clock)?;(measure::<false>(&samples,&mut clock)?,b)};
        if (a.1,a.2)!=(expected.0.wrapping_mul(PASSES as u64),expected.1*PASSES as u64)
            || (a.1,a.2)!=(b.1,b.2) {return Err(());}
        reference_ns[round]=a.0; candidate_ns[round]=b.0;
    }
    clock.check()?;
    Ok(TimingProof{rounds_completed:ROUNDS,samples_per_pass:CORPUS,passes_per_round:PASSES,
        conversions_per_implementation:CORPUS*PASSES*ROUNDS,reference_ns,candidate_ns,
        checksum_per_round:expected.0.wrapping_mul(PASSES as u64),nonzero_per_round:expected.1*PASSES as u64,
        elapsed_ms:u64::try_from(clock.last.checked_duration_since(clock.start).ok_or(())?.as_millis()).map_err(|_|())?})
}

#[test]
fn rounded_packets_match_the_reference() {
    let proof = checks().expect("S16 conversion or helper sink bytes changed");
    assert_eq!((proof.comparisons, proof.mismatches), (475_286, 0));
    assert_eq!(proof.dither_comparisons, 4_096);
    assert_eq!((proof.sink_cases, proof.sink_checks), (4, 24));
    assert_eq!(proof.sink_admitted_samples, 8_194 + 2_050);
    assert_eq!(proof.sink_compared_bytes, proof.sink_admitted_samples * 2);
}

#[test]
#[ignore = "explicit timing run with generated samples"]
fn measure_s16_packing() {
    let result = timing().expect("generated packets must match before timing");
    println!("pcm_fixture {}", serde_json::to_string(&result).unwrap());
}
