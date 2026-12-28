use super::*;
fn state()->Shared {
    let mut s=State::new("a".repeat(32),20);s.queue.enabled=true;s.busy=false;s.work=WorkKind::None;
    s.grant_present=true;s.playback_enabled=true;s.paging_enabled=true;s.phase="ready";
    s.playback.generation=10;s.playback.phase="playing";s.playback.sink_running=true;
    s.tracks_mut().push(Row{art:Default::default(),uri:"spotify:track:0000000000000000000001".into(),
        title:"Current playback".into(),artist:"Artist".into(),duration_ms:Some(1000)});
    queue_actor::seed(&mut s,0,None,None).ok().unwrap();Arc::new(Mutex::new(s))
}
fn request(command:&str)->Value {json!({"v":8,"command":command,"instance_id":"a".repeat(32),"generation":10})}
fn send(value:Value,state:&Shared,jobs:&mpsc::Sender<Job>)->Value {
    let (controls,_)=mpsc::channel(1);let(cancel,_)=watch::channel(None);
    dispatch(serde_json::from_value(value).unwrap(),state,jobs,&controls,&cancel,&Arc::new(Mutex::new(Stats::default())))
}
#[test]
fn v8_settings_validate_exact_parameters_and_fence_current_playback() {
    for (command,key,value) in [("save","saved",json!(true)),("shuffle","on",json!(true)),("repeat","mode",json!("track"))] {
        let mut valid=request(command);valid[key]=value;
        assert!(serde_json::from_value::<Request>(valid.clone()).unwrap().validate().is_ok());
        for field in ["instance_id","generation",key] {
            let mut bad=valid.clone();bad.as_object_mut().unwrap().remove(field);
            assert!(serde_json::from_value::<Request>(bad).unwrap().validate().is_err());
        }
        for (field,value) in [("offset",json!(0)),(key,Value::Null),(key,json!(7))] {
            let mut bad=valid.clone();bad[field]=value;
            assert!(serde_json::from_value::<Request>(bad).map_or(true,|r|r.validate().is_err()));
        }
        for (field,value,error) in [("instance_id",json!("b".repeat(32)),"stale_instance"),("generation",json!(9),"stale_playback")] {
            let shared=state();let(tx,mut rx)=mpsc::channel(1);let mut bad=valid.clone();bad[field]=value;
            assert_eq!(send(bad,&shared,&tx)["error"],error);assert!(rx.try_recv().is_err());
        }
        for pending in [true,false] {
            let shared=state();let(tx,mut rx)=mpsc::channel(1);
            if pending {shared.lock().unwrap().control_queued=true;} else {shared.lock().unwrap().busy=true;}
            assert_eq!(send(valid.clone(),&shared,&tx)["error"],"busy");assert!(rx.try_recv().is_err());
        }
    }
    let mut bad=request("repeat");bad["mode"]=json!("unknown");assert!(serde_json::from_value::<Request>(bad).is_err());
    let bad=json!({"v":8,"command":"status","saved":true});assert!(serde_json::from_value::<Request>(bad).unwrap().validate().is_err());
}
#[test]
fn v8_save_binds_current_after_browser_navigation_and_requires_ack_and_readback() {
    let shared=state();let(tx,mut rx)=mpsc::channel(1);
    shared.lock().unwrap().clear(); // Browser generation changes, playback ownership remains.
    let mut req=request("save");req["saved"]=true.into();
    assert_eq!(send(req,&shared,&tx)["accepted"],true);
    let Job::Save{generation,uri,saved}=rx.try_recv().unwrap() else{panic!("save job")};
    assert_eq!(generation,10);assert_eq!(uri,"spotify:track:0000000000000000000001");assert!(saved);
    assert!(!shared.lock().unwrap().queue.save_forbidden);
    queue_actor::save_finished(&shared,generation,&uri,saved,&Err(Failure::new("collection_forbidden",7)));
    assert_eq!(shared.lock().unwrap().queue.error,Some("save_forbidden"));assert!(shared.lock().unwrap().queue.save_forbidden);
    queue_actor::save_finished(&shared,generation+1,&uri,saved,&Ok(Operation::Complete(())));
    assert!(shared.lock().unwrap().queue.save_forbidden);
    queue_actor::save_finished(&shared,generation,&uri,saved,&Ok(Operation::Complete(())));
    let s=shared.lock().unwrap();assert!(s.queue.save_forbidden);
    let read=serde_json::from_value(json!({"v":7,"command":"queue_status"})).unwrap();
    let q=queue_actor::reply(&read,&s);assert_eq!(q["queue"]["saved"],true);assert_eq!(q["queue"]["repeat"],"off");
}
#[test]
fn v8_capabilities_reflect_runtime_qualification_and_queue_controls() {
    let shared=state();let(tx,_)=mpsc::channel(1);
    let info=||send(json!({"v":8,"command":"info"}),&shared,&tx)["info"]["capabilities"].clone();
    let caps=info();assert_eq!(caps["wifi_resume"],1);assert_eq!(caps["page"],20);assert_eq!(caps["position"],1);assert_eq!(caps["shuffle"],1);assert_eq!(caps["repeat"],1);
    assert_eq!(caps["save"],1);assert_eq!(caps["seek"],1);assert_eq!(caps["lyrics"],1);
    shared.lock().unwrap().queue.save_forbidden=true;assert!(info().get("save").is_none());
    shared.lock().unwrap().queue.reset();assert!(info().get("save").is_none());
    shared.lock().unwrap().queue.session_reset();assert_eq!(info()["save"],1);
    shared.lock().unwrap().grant_present=false;assert!(info().get("save").is_none());
    {let mut s=shared.lock().unwrap();s.grant_present=true;s.queue.enabled=false;}
    assert!(info().get("wifi_resume").is_none());assert!(info().get("save").is_none());
}
#[test]
fn v8_window_selection_and_adjacent_paging_admit_twenty_rows_only() {
    let shared=state();let(tx,mut rx)=mpsc::channel(1);
    {let mut s=shared.lock().unwrap();s.paging_qualified=true;s.paging_root=Some(catalog::paging::Root::Search("x".into()));s.has_more=true;}
    let mut req=json!({"v":8,"command":"search","instance_id":"a".repeat(32),"generation":20,"query":"x","offset":20});
    assert_eq!(send(req.clone(),&shared,&tx)["accepted"],true);assert!(matches!(rx.try_recv(),Ok(Job::Page(_))));
    req["offset"]=json!(5);assert!(serde_json::from_value::<Request>(req).unwrap().validate().is_err());
    for index in [19,20] {let req=json!({"v":8,"command":"select","generation":20,"index":index});
        assert_eq!(serde_json::from_value::<Request>(req).unwrap().validate().is_ok(),index<20);}
}
#[test]
fn v8_full_window_serialization_bound_includes_escaping_art_and_utf8() {
    let shared=state();let mut s=shared.lock().unwrap();
    let row=s.tracks[0].clone();
    for text in ["\\".repeat(128),"\"".repeat(128),"中".repeat(42),"🙂".repeat(32)] {
        *s.tracks_mut()=(0..catalog::ROWS).map(|_|Row{title:text.clone(),artist:"\\".repeat(96),..row.clone()}).collect();
        s.query="\\".repeat(96);s.generation=u64::MAX-1;s.offset=u32::MAX/20*20;
        s.playback.generation=u64::MAX;s.playback.pcm_samples=u64::MAX;s.playback.pcm_nonzero=u64::MAX;
        s.playback.position_ms=86_400_000;s.playback.duration_ms=Some(86_400_000);
        s.library=Some(Arc::new(catalog::library_browser::View{filter_root:None,view:"playlist",title:"\\".repeat(128),entries:vec![],can_previous:false,can_back:false,scanning:false}));
        let mut value=serde_json::to_value(&*s).unwrap();
        let reference=json!({"image_id":"a".repeat(32),"small":false,"default":true});
        let mut now=reference.clone();now["playback_generation"]=u64::MAX.into();
        value["art"]=json!({"epoch":u64::MAX,"rows":(0..20).map(|index|{let mut r=reference.clone();r["index"]=index.into();r}).collect::<Vec<_>>(),"context":reference,"now":now});
        let bytes=serde_json::to_vec(&json!({"v":8,"ok":true,"accepted":false,"error":null,"state":value})).unwrap();
        assert!(bytes.len()<16384);assert!(bytes.len()<=catalog::RESPONSE_MAX);
        // Let libtest capture the diagnostic so it cannot interrupt a test result.
        println!("v8 full-window fixture JSON bytes {}", bytes.len());
    }
}

#[test]
fn v82_discovery_roots_validate_and_fence_catalog_without_touching_playback() {
    for command in ["search_categories","library_recent"] {
        let valid=if command=="search_categories" {json!({"v":8,"command":command,"instance_id":"a".repeat(32),"generation":20,"query":"Doors"})}
            else {json!({"v":8,"command":command,"instance_id":"a".repeat(32),"generation":20})};
        assert!(serde_json::from_value::<Request>(valid.clone()).unwrap().validate().is_ok());
        for key in ["instance_id","generation"] {let mut bad=valid.clone();bad.as_object_mut().unwrap().remove(key);
            assert!(serde_json::from_value::<Request>(bad).unwrap().validate().is_err());}
        for (key,value) in [("offset",json!(0)),("index",json!(0)),("saved",json!(true)),("query",json!("\n"))] {
            let mut bad=valid.clone();bad[key]=value;
            assert!(serde_json::from_value::<Request>(bad).unwrap().validate().is_err());
        }
        for (key,value,error) in [("instance_id",json!("b".repeat(32)),"stale_instance"),("generation",json!(19),"stale_catalog")] {
            let shared=state();let(tx,mut rx)=mpsc::channel(1);let mut bad=valid.clone();bad[key]=value;
            assert_eq!(send(bad,&shared,&tx)["error"],error);assert!(rx.try_recv().is_err());
        }
        let shared=state();let(tx,mut rx)=mpsc::channel(1);let before=shared.lock().unwrap().playback.generation;
        let reply=send(valid,&shared,&tx);assert_eq!(reply["accepted"],true);assert_eq!(reply["state"]["generation"],21);
        assert_eq!(shared.lock().unwrap().playback.generation,before);assert!(matches!(rx.try_recv(),Ok(Job::Library(_))));
        let caps=send(json!({"v":8,"command":"info"}),&shared,&tx);assert_eq!(caps["info"]["capabilities"]["search_categories"],1);
        assert_eq!(caps["info"]["capabilities"]["recent"],1);
    }
}
#[test]
fn v82_save_transient_failures_keep_advertisement_forbidden_withdraws_until_session_reset() {
    for (phase,withdrawn) in [("collection_unavailable",false),("collection_unconfirmed",false),("collection_forbidden",true)] {
        let shared=state();let(tx,mut rx)=mpsc::channel(1);let mut req=request("save");req["saved"]=true.into();
        assert_eq!(send(req.clone(),&shared,&tx)["accepted"],true);
        let Job::Save{generation,uri,saved}=rx.try_recv().unwrap() else {panic!("save")};
        queue_actor::save_finished(&shared,generation,&uri,saved,&Err(Failure::new(phase,7)));
        assert_eq!(shared.lock().unwrap().queue.save_forbidden,withdrawn);
        {let mut s=shared.lock().unwrap();s.busy=false;s.work=WorkKind::None;}
        let caps=send(json!({"v":8,"command":"info"}),&shared,&tx);
        assert_eq!(caps["info"]["capabilities"].get("save").is_none(),withdrawn);
        if withdrawn {assert_eq!(send(req,&shared,&tx)["error"],"save_forbidden");assert!(rx.try_recv().is_err());}
    }
}
#[test]
fn v82_recent_mru_is_private_deduplicated_capped_and_cleared_on_logout() {
    let shared=state();let mut s=shared.lock().unwrap();let row=s.tracks[0].clone();
    for id in 1..=40 {queue_actor::remember(&mut s,catalog::CatalogRow{uri:format!("spotify:track:{id:022}"),title:row.title.clone(),artist:row.artist.clone(),art:row.art,duration_ms:row.duration_ms});}
    assert_eq!(s.recent.len(),32);let old=s.recent[5].clone();queue_actor::remember(&mut s,old.clone());
    assert_eq!(s.recent.len(),32);assert_eq!(s.recent[0].uri,old.uri);
    let wire=serde_json::to_value(&*s).unwrap();assert!(wire.get("recent").is_none());
    s.clear();assert_eq!(s.recent.len(),32);s.queue.reset();assert_eq!(s.recent.len(),32);
    s.fence_shutdown();assert!(s.recent.is_empty());
}
