//! v8.3 playback-scoped admission; no catalog or helper ownership changes.
use super::*;
fn identity(request:&Request,state:&State)->std::result::Result<(),&'static str> {
    request.validate()?;
    if request.instance_id.as_deref()!=Some(state.instance.as_str()){return Err("stale_instance");}
    if request.generation!=Some(state.playback.generation){return Err("stale_playback");}
    if state.mutations_closed||!state.grant_present||!state.playback_enabled {return Err("playback_unqualified");}
    if state.playback.failed||!matches!(state.playback.phase,"playing"|"paused"){return Err("playback_state");}
    if state.playback.load_pending||state.load_queued||state.control_queued {return Err("busy");}
    Ok(())
}
pub fn lyrics_reply(request:&Request,state:&mut State)->Value {
    let result=(|| {
        identity(request,state)?;
        let session=state.active_session.clone().filter(|s|!s.is_invalid()).ok_or("lyrics_unavailable")?;
        let uri=state.playback_handle.as_ref().ok_or("lyrics_unavailable")?.current_track().map_err(|_|"lyrics_unavailable")?;
        if uri.is_empty(){return Err("lyrics_unavailable");}
        Ok(state.lyrics.read(session,&uri,&state.instance,state.playback.generation,request.offset.unwrap() as usize))
    })();
    json!({"v":8,"ok":result.is_ok(),"accepted":false,"error":result.as_ref().err(),"lyrics":result.ok()})
}
pub fn admit_seek(request:&Request,state:&mut State,jobs:&mpsc::Sender<Job>)->std::result::Result<bool,&'static str> {
    identity(request,state)?;
    if state.busy && state.work!=WorkKind::Seek {return Err("busy");}
    if state.playback.control_pending && state.work!=WorkKind::Seek {return Err("busy");}
    let duration=state.playback.duration_ms.ok_or("duration_unavailable")?;
    if duration==0{return Err("duration_unavailable");}
    let target=request.position_ms.unwrap().min(duration-1);
    if state.work!=WorkKind::Seek {
        jobs.try_send(Job::Seek).map_err(|_|"busy")?;
        state.busy=true;state.work=WorkKind::Seek;state.jobs=state.jobs.saturating_add(1);
    }
    state.seek_target=Some((state.playback.generation,target));
    Ok(true)
}
pub async fn run_seek(player:Option<&ResidentPlayer>,state:&Shared,cancel:&mut Cancellation)->Result<()> {
    let player=player.ok_or_else(||Failure::new("resident_seek",9))?;
    loop {
        // One slot and one worker; bursts replace the pending target before decoder I/O.
        tokio::time::sleep(Duration::from_millis(30)).await;
        let target=state.lock().unwrap_or_else(|e|e.into_inner()).seek_target.take();
        let Some((generation,position))=target else {return Ok(());};
        player.seek(generation,position,cancel).await?;
        let mut status=state.lock().unwrap_or_else(|e|e.into_inner());status.refresh();
        if status.seek_target.is_none(){status.busy=false;status.work=WorkKind::None;return Ok(());}
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn request(command:&str)->Value {json!({"v":8,"command":command,"instance_id":"0123456789abcdef0123456789abcdef","generation":3})}
    fn state()->State {let mut s=State::new("0123456789abcdef0123456789abcdef".into(),1);s.grant_present=true;s.playback_enabled=true;s.busy=false;s.work=WorkKind::None;
        s.playback=PlaybackView {phase:"playing",generation:3,duration_ms:Some(1000),..Default::default()};s}
    #[test] fn admission_bounds_coalescing_and_pending_fences() {
        let mut s=state();let (tx,mut rx)=mpsc::channel(1);let mut v=request("seek");v["position_ms"]=99999.into();
        let r:Request=serde_json::from_value(v.clone()).unwrap();assert_eq!(admit_seek(&r,&mut s,&tx),Ok(true));assert_eq!(s.seek_target,Some((3,999)));
        v["position_ms"]=5.into();let r=serde_json::from_value(v).unwrap();assert_eq!(admit_seek(&r,&mut s,&tx),Ok(true));assert_eq!(s.seek_target,Some((3,5)));
        assert!(matches!(rx.try_recv(),Ok(Job::Seek)));assert!(rx.try_recv().is_err());
        for mutate in [(|s:&mut State|s.playback.load_pending=true) as fn(&mut State),|s|s.playback.failed=true,|s|s.load_queued=true,
            |s|s.playback.generation=4,|s|s.playback.phase="loading",|s|s.playback.duration_ms=None] {
            let mut s=state();mutate(&mut s);assert!(admit_seek(&r,&mut s,&tx).is_err());
        }
        let mut s=state();s.playback.phase="paused";assert!(admit_seek(&r,&mut s,&tx).is_ok());
    }
    #[test] fn requests_reject_extras_missing_null_and_stale_lyrics() {
        for command in ["seek","lyrics"] {
            let field=if command=="seek"{"position_ms"}else{"offset"};let mut v=request(command);v[field]=0.into();
            assert!(serde_json::from_value::<Request>(v.clone()).unwrap().validate().is_ok());
            for key in ["instance_id","generation",field] {let mut bad=v.clone();bad.as_object_mut().unwrap().remove(key);assert!(serde_json::from_value::<Request>(bad).unwrap().validate().is_err());}
            v[field]=Value::Null;assert!(serde_json::from_value::<Request>(v).is_err());
        }
        let mut v=request("lyrics");v["offset"]=0.into();let r=serde_json::from_value(v).unwrap();let mut s=state();s.playback.generation=4;
        assert_eq!(lyrics_reply(&r,&mut s)["error"],"stale_playback");
        let mut v=request("status");v["position_ms"]=0.into();assert!(serde_json::from_value::<Request>(v).unwrap().validate().is_err());
    }
}
