use super::*;
fn state()->State{
    let mut s=State::new("a".repeat(32),20);s.queue.enabled=true;s.busy=false;s.work=WorkKind::None;
    s.grant_present=true;s.playback_enabled=true;s.playback.generation=10;s.playback.phase="stopped";
    s.query="synthetic query".into();s.tracks.push(Row{art:Default::default(),uri:"spotify:track:0000000000000000000001".into(),title:"Synthetic title".into(),artist:"Synthetic artist".into(),duration_ms:Some(1000)});
    seed(&mut s,0,None,None).ok().unwrap();s
}
fn req(command:&str,generation:u64)->Request{serde_json::from_value(json!({"v":7,"command":command,"instance_id":"a".repeat(32),"generation":generation})).unwrap()}
fn read()->Request{serde_json::from_value(json!({"v":7,"command":"queue_status"})).unwrap()}
#[test]
fn spotify_queue_current_metadata_survives_catalog_navigation(){let mut s=state();let before=reply(&read(),&s)["queue"]["current"].clone();s.clear();s.query="another query".into();assert_eq!(reply(&read(),&s)["queue"]["current"],before);assert!(s.tracks.is_empty());}
#[test]
fn spotify_queue_read_has_instance_and_no_uri_or_account(){let s=state();let value=reply(&read(),&s);assert_eq!(value["queue"]["instance_id"],"a".repeat(32));assert_eq!(value["queue"].as_object().unwrap().len(),15);assert_eq!(value["queue"]["current"].as_object().unwrap().len(),3);assert!(!value.to_string().contains("spotify:track"));}
#[test]
fn spotify_queue_next_checks_generation_instance_and_one_pending_owner(){let mut s=state();let(tx,mut rx)=mpsc::channel(1);assert_eq!(admit(&req("next",9),&mut s,&tx),Err("stale_playback"));let mut wrong=req("next",10);wrong.instance_id=Some("b".repeat(32));assert_eq!(admit(&wrong,&mut s,&tx),Err("stale_instance"));assert_eq!(admit(&req("next",10),&mut s,&tx),Ok(true));assert!(matches!(rx.try_recv(),Ok(Job::QueueStep(_))));assert_eq!(admit(&req("next",10),&mut s,&tx),Err("busy"));}
#[test]
fn spotify_queue_provider_failure_keeps_auth_catalog_and_truthful_output(){let shared=Arc::new(Mutex::new(state()));let before=serde_json::to_value(&*shared.lock().unwrap()).unwrap();let result=Err(Failure::new("queue_radio",7));finish(&shared,&result);let s=shared.lock().unwrap();let after=serde_json::to_value(&*s).unwrap();for key in ["tracks","generation","grant_present","query","playback"]{assert_eq!(before[key],after[key]);}assert_eq!(s.queue.error,Some("radio_unavailable"));assert!(!s.queue.owner.as_ref().unwrap().model.view().auto_enabled);}
#[test]
fn spotify_queue_failure_preserves_sink_and_pending_ownership(){let mut s=state();s.playback.sink_running=true;s.playback.control_pending=true;s.playback.load_pending=true;s.playback_failed();assert!(s.playback.sink_running&&s.playback.control_pending&&s.playback.load_pending);assert!(s.queue.owner.as_ref().unwrap().model.view().failed);let(tx,_)=mpsc::channel(1);assert!(admit(&req("next",10),&mut s,&tx).is_err());}
#[test]
fn spotify_queue_capability_is_conditional_and_merges_art(){for enabled in [false,true]{let mut s=state();s.queue.enabled=enabled;s.artwork=catalog::artwork::Engine::new(true);let shared=Arc::new(Mutex::new(s));let(tx,_)=mpsc::channel(1);let(cx,_)=mpsc::channel(1);let(cancel,_)=watch::channel(None);let info=dispatch(serde_json::from_value(json!({"v":7,"command":"info"})).unwrap(),&shared,&tx,&cx,&cancel,&Arc::new(Mutex::new(Stats::default())));assert_eq!(info["info"]["capabilities"]["art"],1);assert_eq!(info["info"]["capabilities"].get("queue").is_some(),enabled);}}
#[tokio::test(flavor="current_thread")]
async fn spotify_queue_priority_stop_drops_held_fetch_and_disarms(){let shared=Arc::new(Mutex::new(state()));{let mut s=shared.lock().unwrap();s.work=WorkKind::Select;s.control_queued=true;}let(tx,mut rx)=mpsc::channel(1);tx.send(Control{kind:ControlKind::Stop,generation:10}).await.ok().unwrap();let(_stop,stop)=watch::channel(false);let(_cancel,cancel)=watch::channel(None);let result=during(std::future::pending::<Result<()>>(),true,None,&shared,&Arc::new(Mutex::new(Stats::default())),&mut rx,&stop,&cancel,None).await;assert!(matches!(result,Ok(Operation::Stopped)));let s=shared.lock().unwrap();assert!(!s.queue.owner.as_ref().unwrap().model.view().auto_enabled);assert!(s.grant_present&&!s.control_queued);}
#[test]
fn spotify_queue_legacy_select_allows_playing_only_when_enabled(){for enabled in [false,true]{let mut s=state();s.queue.enabled=enabled;s.playback.phase="playing";s.playback.sink_running=true;let shared=Arc::new(Mutex::new(s));let(tx,mut rx)=mpsc::channel(1);let(cx,_)=mpsc::channel(1);let(cancel,_)=watch::channel(None);let request=serde_json::from_value(json!({"v":7,"command":"select","generation":20,"index":0})).unwrap();let reply=dispatch(request,&shared,&tx,&cx,&cancel,&Arc::new(Mutex::new(Stats::default())));assert_eq!(reply["accepted"],enabled);assert_eq!(rx.try_recv().is_ok(),enabled);}}

#[test]
fn spotify_queue_failed_retry_rearms_art_for_fresh_generation_and_normal_select() {
    use librespot_protocol::metadata::{Image,ImageGroup,image::Size};
    let mut s=state();s.artwork=catalog::artwork::Engine::new(true);
    s.tracks[0].art=catalog::artwork::ImagePair::from_group(Some(&ImageGroup{image:vec![Image{file_id:Some(vec![1;20]),size:Some(protobuf::EnumOrUnknown::new(Size::SMALL)),..Default::default()}],..Default::default()}));
    let pair=s.tracks[0].art;
    s.artwork.selected(pair,10);
    assert!(s.artwork.manifest(20,&[],Default::default(),10,false,true)["now"].is_null());
    rearm_selection_art(&mut s,0,12).ok().unwrap();
    assert!(s.artwork.manifest(20,&[],Default::default(),12,false,false)["now"].is_null());
    let recovered=s.artwork.manifest(20,&[],Default::default(),13,true,false);
    assert!(!recovered["now"].is_null());assert_eq!(recovered["now"]["playback_generation"],13);
    rearm_selection_art(&mut s,0,13).ok().unwrap();
    assert!(!s.artwork.manifest(20,&[],Default::default(),14,true,false)["now"].is_null());
}
