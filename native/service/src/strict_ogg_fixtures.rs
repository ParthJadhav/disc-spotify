//! Public synthetic encoded Ogg fixtures. All decoding/PCM stays in RAM.
//! Structural completion is distinct from a codec-integrity certificate.
use crate::{Failure, Result, resident_player::{CompletionView, ResidentPlayer}};
use librespot_core::{Session, config::SessionConfig};
use librespot_playback::decoder::{AudioDecoder, SymphoniaDecoder};
use serde::Serialize;
use std::{io::Cursor, path::{Path, PathBuf}, time::{Duration, Instant}};

pub(crate) const RAW_FRAMES:u64=132_352;
pub(crate) const SHORT_FRAMES:u64=5_120;
const RAW:&[u8]=include_bytes!("../fixtures/highpacket.ogg");
const TONE:&[u8]=include_bytes!("../fixtures/tone.ogg");
pub(crate) fn raw_encoded()->Vec<u8> {RAW.to_vec()}
fn fail()->Failure {Failure::new("strict_ogg_fixture",9)}
fn check(count:&mut u32,value:bool)->Result<()> {
    if !value {return Err(fail());} *count=count.checked_add(1).ok_or_else(fail)?;Ok(())
}
#[derive(Serialize)]
pub struct Proof {
    pub checks:u32, pub cases:u32, pub raw_continuation_cases:u32,
    pub encoded_negative_cases:u32, pub request_seek_checks:u32, pub subfile_checks:u32,
    pub player_failed_seek_cases:u32, pub initial_position_refusal_cases:u32, pub resume_start_refusal_cases:u32,
    pub completion_control_checks:u32, pub completion_control_cases:u32,
    pub external_streams:u32, pub external_samples:u64,
    pub certified_player_completions:u32, pub same_track_encoded_reuse_cases:u32,
}
#[derive(Clone)]
struct Page {bytes:Vec<u8>, complete:Vec<Vec<u8>>, pending:Vec<u8>}
fn crc(page:&mut [u8]) {
    page[22..26].fill(0);let mut value=0u32;
    for &byte in page.iter() {value^=u32::from(byte)<<24;
        for _ in 0..8 {value=if value&0x8000_0000!=0 {(value<<1)^0x04c1_1db7} else {value<<1};}}
    page[22..26].copy_from_slice(&value.to_le_bytes());
}
fn pages(bytes:&[u8])->Result<Vec<Page>> {
    let mut position=0usize;let mut pending=Vec::new();let mut result=Vec::new();
    while position<bytes.len() {
        if bytes.len()-position<27 || &bytes[position..position+4]!=b"OggS" {return Err(fail());}
        let n=usize::from(bytes[position+26]);let table_end=position+27+n;
        if table_end>bytes.len() {return Err(fail());}
        let size=27+n+bytes[position+27..table_end].iter().map(|v|usize::from(*v)).sum::<usize>();
        if position+size>bytes.len() {return Err(fail());}
        let page=&bytes[position..position+size];
        if (page[5]&1!=0)!=!pending.is_empty() {return Err(fail());}
        let mut cursor=27+n;let mut complete=Vec::new();
        for &lace in &page[27..27+n] {
            let end=cursor+usize::from(lace);pending.extend_from_slice(&page[cursor..end]);cursor=end;
            if lace<255 {complete.push(std::mem::take(&mut pending));}
        }
        result.push(Page {bytes:page.to_vec(),complete,pending:pending.clone()});position+=size;
    }
    if !pending.is_empty(){return Err(fail());}Ok(result)
}
/// Geometry-only tone prefix: original headers and six unchanged actual audio packets.
/// The first lapping packet has zero duration; five 1024-frame packets follow.
/// Actual strict decode and helper counter assertions independently verify 5120 frames.
pub(crate) fn short_encoded()->Result<Vec<u8>> {
    if RAW.len()!=176_130 || TONE.len()!=105_786 {return Err(fail());}
    let source=pages(TONE)?;if source.len()!=32 || source[2].complete.len()<6{return Err(fail());}
    let mut laces=Vec::new();let mut body=Vec::new();
    for packet in source[2].complete.iter().take(6) {
        laces.extend(std::iter::repeat(255u8).take(packet.len()/255));
        laces.push((packet.len()%255) as u8);body.extend_from_slice(packet);
    }
    if laces.len()>255{return Err(fail());}
    let mut last=source[2].bytes[..27].to_vec();last[5]=4;last[26]=laces.len() as u8;
    last[6..14].copy_from_slice(&SHORT_FRAMES.to_le_bytes());last.extend(laces);last.extend(body);crc(&mut last);
    Ok([source[0].bytes.clone(),source[1].bytes.clone(),last].concat())
}
pub(crate) async fn install_encoded(player:&ResidentPlayer,bytes:Vec<u8>,declared_len:Option<u64>,reuse:bool)->Result<()> {
    let receiver=if reuse {player.enqueue_strict_ogg_reuse_fixture(bytes,declared_len)?}
        else {player.enqueue_strict_ogg_fixture(bytes,declared_len)?};
    tokio::time::timeout(Duration::from_secs(3),receiver).await.map_err(|_|fail())?
        .map_err(|_|fail())?.map_err(|_|fail())
}
pub(crate) async fn terminal(player:&ResidentPlayer)->Result<CompletionView> {
    let until=Instant::now()+Duration::from_secs(8);
    loop {let view=player.handle().completion_snapshot()?;if view.terminal_observed{return Ok(view);}
        if Instant::now()>=until{return Err(fail());}tokio::time::sleep(Duration::from_millis(2)).await;}
}
fn session()->Session {
    let mut config=SessionConfig::default();config.autoplay=Some(false);config.tmp_dir=PathBuf::from("/scratch");Session::new(config,None)
}
async fn close(player:&mut ResidentPlayer,count:&mut u32)->Result<()> {
    let joined=player.close().await;let view=player.handle().snapshot()?;
    check(count,joined.is_ok()&&view.phase=="closed"&&view.join_complete&&!view.sink_running&&!view.control_pending&&!view.load_pending)
}
async fn certified(player:&ResidentPlayer,frames:u64,count:&mut u32)->Result<CompletionView> {
    let completion=terminal(player).await?;
    check(count,completion.reason=="decoder_exhausted"&&!completion.failed&&!completion.decoder_integrity_verified)?;
    check(count,completion.sink_stop_ack&&completion.helper_stop_ack&&completion.pcm_samples==frames*2
        &&completion.pcm_nonzero>0&&completion.pcm_nonzero<=completion.pcm_samples)?;
    let playback=player.handle().snapshot()?;
    check(count,playback.phase=="stopped"&&!playback.sink_running&&!playback.failed&&!playback.control_pending&&!playback.load_pending)?;
    let evidence=player.handle().structural_snapshot()?.ok_or_else(fail)?;
    check(count,evidence.complete_for(evidence.play_request_id)&&evidence.witness.structurally_complete
        &&evidence.witness.prefix_verified&&evidence.witness.packet_queue_drained&&!evidence.witness.decoder_integrity_verified)?;
    tokio::time::sleep(Duration::from_millis(200)).await;
    let after=player.handle().completion_snapshot()?;
    check(count,after.generation==completion.generation&&after.reason==completion.reason
        &&after.pcm_samples==completion.pcm_samples&&after.pcm_nonzero==completion.pcm_nonzero&&!after.failed)?;
    Ok(completion)
}
async fn raw_and_reuse(path:&Path,count:&mut u32)->Result<()> {
    let session=session();let constructed=ResidentPlayer::new_helper_fixture(session.clone(),path.to_owned());
    let mut player=match constructed {Ok(p)=>p,Err(error)=>{session.shutdown();return Err(error);}};
    let result=async {
        install_encoded(&player,RAW.to_vec(),None,false).await?;
        let first=certified(&player,RAW_FRAMES,count).await?;
        let first_evidence=player.handle().structural_snapshot()?.ok_or_else(fail)?;
        check(count,first_evidence.witness.pages_verified==6&&first_evidence.witness.bytes_verified==176_130
            &&first_evidence.witness.eos_granule==Some(RAW_FRAMES))?;
        let mut cancellation:crate::Cancellation=Box::pin(std::future::pending());
        player.stop(&mut cancellation).await?;
        check(count,player.completion_fixture_stats()?.2==1)?;
        // Same synthetic track/file, actual production ended-track load/reuse route.
        install_encoded(&player,RAW.to_vec(),None,true).await?;
        let pending=player.handle().completion_snapshot()?;
        check(count,pending.generation>first.generation&&pending.reason=="none"&&!pending.terminal_observed
            &&!pending.sink_stop_ack&&!pending.helper_stop_ack&&!pending.failed&&pending.pcm_samples==0
            &&player.handle().structural_snapshot()?.is_none())?;
        let second=certified(&player,RAW_FRAMES,count).await?;
        let second_evidence=player.handle().structural_snapshot()?.ok_or_else(fail)?;
        check(count,second.generation>first.generation&&second_evidence.play_request_id!=first_evidence.play_request_id)?;
        check(count,!first_evidence.complete_for(second_evidence.play_request_id)&&player.completion_fixture_stats()?.2==2)?;
        Ok(())
    }.await;
    let joined=close(&mut player,count).await;session.shutdown();result.and(joined)
}
fn drain_decoder(decoder:&mut SymphoniaDecoder)->Result<u64> {
    let mut samples=0u64;let mut packets=0u32;
    loop {match decoder.next_packet().map_err(|_|fail())? {
        Some((_,packet))=>{packets+=1;if packets>4096{return Err(fail());}
            samples=samples.checked_add(packet.samples().map_err(|_|fail())?.len() as u64).ok_or_else(fail)?;},
        None=>return Ok(samples),
    }}
}
fn seek_requests(count:&mut u32)->Result<u32> {
    let began=*count;let mut decoder=SymphoniaDecoder::new_strict(Cursor::new(RAW.to_vec())).map_err(|_|fail())?;
    check(count,decoder.structural_evidence().is_none())?;
    decoder.bind_play_request(17,0).map_err(|_|fail())?;
    check(count,drain_decoder(&mut decoder)?==RAW_FRAMES*2)?;
    let first=decoder.structural_evidence().ok_or_else(fail)?;
    check(count,first.complete_for(17)&&!first.complete_for(18))?;
    decoder.bind_play_request(18,0).map_err(|_|fail())?;
    check(count,decoder.structural_evidence().is_none())?;
    check(count,drain_decoder(&mut decoder)?==RAW_FRAMES*2)?;
    let second=decoder.structural_evidence().ok_or_else(fail)?;
    check(count,second.complete_for(18)&&second.proof_epoch>first.proof_epoch)?;
    decoder.bind_play_request(19,1000).map_err(|_|fail())?;
    check(count,decoder.structural_evidence().is_none())?;
    check(count,drain_decoder(&mut decoder)?<RAW_FRAMES*2)?;
    check(count,!decoder.structural_evidence().is_some_and(|e|e.complete_for(19)))?;
    check(count,decoder.seek(u32::MAX).is_err())?;
    check(count,decoder.structural_evidence().is_none())?;
    // A nonzero requested seek that rounds to packet zero must not reacquire the prefix.
    decoder.bind_play_request(21,1).map_err(|_|fail())?;
    check(count,decoder.structural_evidence().is_none())?;
    let suffix=drain_decoder(&mut decoder)?;
    check(count,suffix>0&&suffix<=RAW_FRAMES*2)?;
    check(count,!decoder.structural_evidence().is_some_and(|e|e.complete_for(21)))?;
    decoder.bind_play_request(20,0).map_err(|_|fail())?;
    check(count,drain_decoder(&mut decoder)?==RAW_FRAMES*2)?;
    check(count,decoder.structural_evidence().is_some_and(|e|e.complete_for(20)))?;
    Ok(*count-began)
}
fn mutations()->Result<Vec<(Vec<u8>,Option<u64>)>> {
    let original=pages(RAW)?;let mut cases=Vec::new();
    let mut truncated=RAW.to_vec();truncated.pop();cases.push((truncated,None));
    let mut no_eos=original.clone();no_eos.last_mut().ok_or_else(fail)?.bytes[5]&=!4;
    crc(&mut no_eos.last_mut().ok_or_else(fail)?.bytes);cases.push((no_eos.iter().flat_map(|p|p.bytes.clone()).collect(),None));
    let mut crc_damage=RAW.to_vec();let last=crc_damage.len()-1;crc_damage[last]^=1;cases.push((crc_damage,None));
    let mut trailing=RAW.to_vec();trailing.push(0);cases.push((trailing,None));
    cases.push((RAW.to_vec(),Some(RAW.len() as u64+1))); // Claimed physical bytes cannot manufacture EOF.
    let mut continued=original.clone();continued[3].bytes[5]&=!1;crc(&mut continued[3].bytes);
    cases.push((continued.iter().flat_map(|p|p.bytes.clone()).collect(),None));
    Ok(cases)
}
pub async fn checks(path:&Path)->Result<Proof> {
    crate::host_only(true)?;let mut count=0;
    let raw=pages(RAW)?;
    check(&mut count,raw.len()==6&&raw[2].pending.len()==765&&raw[3].bytes[5]&1!=0
        &&raw[4].pending.len()==765&&raw[5].bytes[5]&5==5)?;
    raw_and_reuse(path,&mut count).await?;
    let request_seek_checks=seek_requests(&mut count)?;
    let subfile_checks=librespot_playback::player::strict_subfile_fixture_checks().map_err(|_|fail())?;
    if subfile_checks!=14{return Err(fail());}
    count=count.checked_add(subfile_checks).ok_or_else(fail)?;
    let cases=mutations()?;
    for (index,(bytes,length)) in cases.iter().enumerate() {
        crate::completion_fixtures::encoded_negative(40+index as u32,bytes.clone(),*length,&mut count).await?;
    }
    crate::completion_fixtures::player_failed_seek(&mut count).await?;
    crate::completion_fixtures::initial_position_refusal(TONE.to_vec(),&mut count).await?;
    crate::completion_fixtures::resume_start_refusal(TONE.to_vec(),&mut count).await?;
    let controls=crate::completion_fixtures::checks(path).await?;
    count=count.checked_add(controls.checks).ok_or_else(fail)?;
    Ok(Proof {checks:count,cases:controls.cases+7+cases.len() as u32,raw_continuation_cases:1,
        encoded_negative_cases:cases.len() as u32,request_seek_checks,subfile_checks,player_failed_seek_cases:1,initial_position_refusal_cases:1,resume_start_refusal_cases:1,
        completion_control_checks:controls.checks,completion_control_cases:controls.cases,
        external_streams:controls.external_streams+2,external_samples:controls.external_samples+RAW_FRAMES*4,
        certified_player_completions:4,same_track_encoded_reuse_cases:2})
}
