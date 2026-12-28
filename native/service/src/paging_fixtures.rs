//! Generated catalog bodies/authentication only, driven through actual private
//! actor IPC. This is not real-server paging, native authentication or PCM proof.
use super::*;

fn fail()->Failure{Failure::new("catalog_paging_actor_fixture",9)}
fn check(value:bool,checks:&mut u32)->Result<()>{if !value{return Err(fail());}*checks=checks.checked_add(1).ok_or_else(fail)?;Ok(())}
async fn request(value:Value)->Result<Value>{
    let exchange=async {
        let mut socket=UnixStream::connect(crate::service_config::catalog_socket()).await.map_err(|_|fail())?;
        let mut bytes=serde_json::to_vec(&value).map_err(|_|fail())?;bytes.push(b'\n');
        socket.write_all(&bytes).await.map_err(|_|fail())?;
        let mut response=Vec::new();
        loop{let mut byte=[0];if socket.read(&mut byte).await.map_err(|_|fail())?!=1{return Err(fail());}
            if byte[0]==b'\n'{break;}if response.len()>=catalog::RESPONSE_MAX{return Err(fail());}response.push(byte[0]);}
        serde_json::from_slice(&response).map_err(|_|fail())
    };
    tokio::time::timeout(Duration::from_secs(1),exchange).await.map_err(|_|fail())?
}
async fn state(phase:&str)->Result<Value>{
    let deadline=Instant::now()+Duration::from_secs(4);
    loop{if let Ok(reply)=request(json!({"v":7,"command":"status"})).await{
        if reply.pointer("/state/phase").and_then(Value::as_str)==Some(phase)
            && reply.pointer("/state/busy").and_then(Value::as_bool)==Some(false){return Ok(reply);}}
        if Instant::now()>deadline{return Err(fail());}tokio::time::sleep(Duration::from_millis(5)).await;}
}
async fn info()->Result<String>{
    let value=request(json!({"v":7,"command":"info"})).await?;
    value.pointer("/info/instance_id").and_then(Value::as_str).map(str::to_owned).ok_or_else(fail)
}
fn generation(state:&Value)->Result<u64>{state.pointer("/state/generation").and_then(Value::as_u64).ok_or_else(fail)}
fn public_track(index:u32)->Result<String>{
    Ok(format!("spotify:track:{}",librespot_core::SpotifyId{id:u128::from(index+1)}.to_base62().map_err(|_|fail())?))
}

// Only the isolated Linux test container builds these peers. The CLI, including
// its qualification build, never launches a client or accepts a client path.
#[cfg(all(test, feature = "offline-native-catalog-test"))]
#[tokio::test]
#[ignore = "requires the isolated C clients in scripts/test-native.sh"]
async fn catalog_client_round_trip() {
    assert!(host_only(true).is_ok());
    assert!(crate::service_config::settings().is_none());
    check_browser("/private/paging-client").await;
    check_browser("/private/catalog_touch_test").await;
}

// Give each client a fresh service and vault. The touch client navigates
// through LVGL. The protocol client owns teardown for both scenarios.
#[cfg(all(test, feature = "offline-native-catalog-test"))]
async fn check_browser(browser: &'static str) {
    let dir = crate::service_config::vault_dir();
    assert!(fs::read_dir(dir).unwrap().next().is_none());
    assert!(!crate::service_config::catalog_socket().exists());
    let vault = Vault::open(dir).unwrap_or_else(|_| panic!("open synthetic vault"));
    assert!(matches!(vault.save(&fixture_payload()), Ok(Commit::Durable)));
    drop(vault);

    let fixture = Arc::new(Mutex::new(epoch_recovery::Fixture {
        paging: true,
        ..Default::default()
    }));
    let counts = Arc::new(Mutex::new(Stats::default()));
    let (stop, stopped) = watch::channel(false);
    let service = supervise_epochs(counts.clone(), Some(fixture.clone()), stopped);
    tokio::pin!(service);
    let driver = async {
        assert!(state("signed_in").await.is_ok());
        let instance = info().await.unwrap_or_else(|_| panic!("fixture discovery failed"));
        // Reconnect with a fresh client while a selection is still pending.
        // Check the actual admitted row before allowing Stop to cancel it.
        for (step, client) in [("browse", browser), ("stop", "/private/paging-client")] {
            let pin = instance.clone();
            let status = tokio::task::spawn_blocking(move || {
                std::process::Command::new(client)
                    .args([step, &pin])
                    .status()
            }).await.unwrap().unwrap();
            assert!(status.success(), "{client} {step} failed: {status}");
            if step == "browse" {
                let expected = public_track(22).unwrap_or_else(|_| panic!("fixture track"));
                let deadline = Instant::now() + Duration::from_secs(2);
                while fixture.lock().unwrap().paging_selected.is_none() {
                    assert!(Instant::now() < deadline, "selection never reached the actor");
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
                assert_eq!(fixture.lock().unwrap().paging_selected, Some((expected, 2)));
            }
        }
    };
    tokio::select! {
        _ = driver => stop.send_replace(true),
        _ = &mut service => panic!("fixture stopped before the client"),
    };
    assert!(service.await.is_ok());
    assert!(!crate::service_config::catalog_socket().exists());
    assert!(fs::read_dir(dir).unwrap().next().is_none());
    let observed = counts.lock().unwrap();
    assert!(observed.logout_completed);
    assert_eq!((observed.authorize_requests, observed.poll_requests), (0, 0));
}

async fn queued_logout_checks(checks:&mut u32,observe_logout_state:bool)->Result<()> {
    if fs::read_dir(crate::service_config::vault_dir()).map_err(|_|fail())?.next().is_some(){return Err(fail());}
    let vault=Vault::open(crate::service_config::vault_dir()).map_err(|_|fail())?;
    if vault.save(&fixture_payload()).map_err(|_|fail())?!=Commit::Durable{return Err(fail());}drop(vault);
    let (release,gate)=tokio::sync::oneshot::channel();
    let fixture=Arc::new(Mutex::new(epoch_recovery::Fixture{paging:true,paging_poll_gate:Some(gate),
        skip_player:observe_logout_state,..Default::default()}));
    let counts=Arc::new(Mutex::new(Stats::default()));let (stop,stopped)=watch::channel(false);
    let mut observation=None;
    let expected_playback=serde_json::to_value(PlaybackView::default()).map_err(|_|fail())?;
    let mut queued_playback=expected_playback.clone();queued_playback["control_pending"]=json!(true);
    let (driver_result,service_result)={
        let service=supervise_epochs(counts.clone(),Some(fixture.clone()),stopped);tokio::pin!(service);
        let driver=async {
            let initial=state("signed_in").await?;let instance=info().await?;
            let deadline=Instant::now()+Duration::from_secs(2);
            while !fixture.lock().unwrap_or_else(|e|e.into_inner()).paging_gate_waiting {
                if Instant::now()>deadline{return Err(fail());}tokio::time::sleep(Duration::from_millis(5)).await;
            }
            check(request(json!({"v":7,"command":"search","query":"a","offset":0})).await?["accepted"]==true,checks)?;
            let queued=request(json!({"v":7,"command":"status"})).await?;
            check(queued["state"]["phase"]=="searching"&&queued["state"]["busy"]==true
                &&fixture.lock().unwrap_or_else(|e|e.into_inner()).paging_jobs_polled==0,checks)?;
            // Both ACKs complete before releasing the worker. The biased
            // production select must reconcile the still-unpolled Job::Page.
            let logout=request(json!({"v":7,"command":"logout","instance_id":instance,"generation":0})).await?;
            check(logout["accepted"]==true,checks)?;
            let queued_completion=if observe_logout_state {
                Some(request(json!({"v":7,"command":"completion"})).await?)
            } else {None};
            check(fixture.lock().unwrap_or_else(|e|e.into_inner()).paging_jobs_polled==0,checks)?;
            release.send(()).map_err(|_|fail())?;
            let signedout=state("signed_out").await?;
            check(signedout["state"]["grant_present"]==false&&signedout["state"]["error"].is_null()
                &&signedout["state"]["paging_qualified"]==false,checks)?;
            check(fixture.lock().unwrap_or_else(|e|e.into_inner()).paging_jobs_polled==0,checks)?;
            check(fs::read_dir(crate::service_config::vault_dir()).map_err(|_|fail())?.next().is_none(),checks)?;
            if let Some(queued_completion)=queued_completion {
                let settled_completion=request(json!({"v":7,"command":"completion"})).await?;
                let field_defaults=|actual:Option<&Value>|Value::Object([
                    "phase","generation","pcm_samples","pcm_nonzero","sink_running",
                    "failed","control_pending","load_pending","join_complete"].into_iter()
                    .map(|key|(key.to_owned(),json!(actual.and_then(|v|v.get(key))==expected_playback.get(key))))
                    .collect());
                observation=Some(json!({"event":"resident_logout_state_fixture_observation",
                    "fixture_only":true,"hardware_actions":0,"account_content_exposed":false,
                    "credential_bytes_exposed":false,"pcm_files":false,
                    "initial_playback_default":initial.pointer("/state/playback")==Some(&expected_playback),
                    "queued_ack_control_pending":logout.pointer("/state/playback/control_pending").and_then(Value::as_bool),
                    "queued_ack_playback_default":logout.pointer("/state/playback")==Some(&expected_playback),
                    "queued_ack_playback_control_only":logout.pointer("/state/playback")==Some(&queued_playback),
                    "queued_playback_fields_default":field_defaults(logout.pointer("/state/playback")),
                    "queued_completion_default":queued_completion==completion_reply(Ok(CompletionView::default())),
                    "settled_control_pending":signedout.pointer("/state/playback/control_pending").and_then(Value::as_bool),
                    "settled_playback_default":signedout.pointer("/state/playback")==Some(&expected_playback),
                    "settled_playback_fields_default":field_defaults(signedout.pointer("/state/playback")),
                    "settled_completion_default":settled_completion==completion_reply(Ok(CompletionView::default()))}));
            }
            Ok::<_,Failure>(())
        };tokio::pin!(driver);
        let (result,early)=tokio::select!{result=&mut driver=>(result,None),result=&mut service=>(Err(fail()),Some(result))};
        stop.send_replace(true);let joined=if let Some(result)=early{result}else{service.await};(result,joined)
    };
    driver_result?;service_result?;
    check(!crate::service_config::catalog_socket().exists(),checks)?;
    check(counts.lock().unwrap_or_else(|e|e.into_inner()).logout_completed,checks)?;
    if let Some(observation)=observation {
        // The actor has already joined and its synthetic vault/socket are empty.
        // Print fixed booleans before the regression assertion can fail.
        let mut observation=observation;
        observation["owned_actor_joined"]=json!(true);
        observation["synthetic_vault_empty"]=json!(true);
        observation["socket_removed"]=json!(true);
        {
            let f=fixture.lock().unwrap_or_else(|e|e.into_inner());
            observation["fixture_skip_player"]=json!(f.skip_player);
            observation["fixture_auto_player_eligible"]=json!(!f.skip_player&&f.sessions>0);
            observation["fixture_auto_player_constructed"]=json!(f.auto_players_constructed>0);
            observation["fixture_session_observed"]=json!(f.sessions>0);
        }
        let line=serde_json::to_string(&observation).map_err(|_|fail())?;
        if line.len()>=2048{return Err(fail());}
        librespot_core::disc_println!("{}",line);
        check(observation["fixture_skip_player"]==true
            &&observation["fixture_auto_player_eligible"]==false
            &&observation["fixture_auto_player_constructed"]==false
            &&observation["fixture_session_observed"]==true
            &&observation["initial_playback_default"]==true,checks)?;
        check(observation["queued_ack_control_pending"]==true
            &&observation["queued_ack_playback_control_only"]==true
            &&observation["queued_completion_default"]==true,checks)?;
        check(observation["settled_control_pending"]==false
            &&observation["settled_playback_default"]==true
            &&observation["settled_completion_default"]==true,checks)?;
    }
    Ok(())
}

pub(super) async fn logout_state_checks()->Result<Value>{
    host_only(true)?;
    let mut checks=0;
    queued_logout_checks(&mut checks,true).await?;
    Ok(json!({"event":"resident_logout_state_fixture_summary","success":true,
        "fixture_only":true,"checks":checks,"actual_actor_ipc":true,
        "owned_actor_joined":true,"synthetic_vault_empty":true,"socket_removed":true,
        "selection_requested":false,"player_constructed":false,"decoded_pcm_qualified":false,
        "account_content_exposed":false,"credential_bytes_exposed":false,
        "pcm_files":false,"hardware_actions":0}))
}

pub(super) async fn checks()->Result<Value>{
    host_only(true)?;
    // This CLI owns synthetic vault contents only and refuses any preexisting
    // storage before creating a key or mock reusable credential.
    if fs::read_dir(crate::service_config::vault_dir()).map_err(|_|fail())?.next().is_some(){return Err(fail());}
    let vault=Vault::open(crate::service_config::vault_dir()).map_err(|_|fail())?;
    if vault.save(&fixture_payload()).map_err(|_|fail())?!=Commit::Durable{return Err(fail());}
    drop(vault);
    let mut parser_checks=catalog::fixture_checks()?;
    parser_checks=parser_checks.checked_add(catalog::paging::fixture_checks().await?).ok_or_else(fail)?;
    let fixture=Arc::new(Mutex::new(epoch_recovery::Fixture{paging:true,..Default::default()}));
    let counts=Arc::new(Mutex::new(Stats::default()));
    let (stop,stopped)=watch::channel(false);
    let mut actor_checks=0;
    let (driver_result,service_result)={
        let service=supervise_epochs(counts.clone(),Some(fixture.clone()),stopped);tokio::pin!(service);
        let driver=async {
            let deadline=Instant::now()+Duration::from_secs(4);
            loop{if let Ok(v)=request(json!({"v":7,"command":"status"})).await{if v["state"]["phase"]=="signed_in"{break;}}
                if Instant::now()>deadline{return Err(fail());}tokio::time::sleep(Duration::from_millis(5)).await;}
            let instance=info().await?;
            let first=request(json!({"v":7,"command":"search","query":"a","offset":0})).await?;
            check(first["ok"]==true&&first["accepted"]==true,&mut actor_checks)?;
            let mut current=state("ready").await?;
            check(current["state"]["paging_qualified"]==true&&current["state"]["offset"]==0&&current["state"]["has_more"]==true,&mut actor_checks)?;
            let original_generation=generation(&current)?;
            for offset in (20..=240).step_by(20){
                let previous=generation(&current)?;
                let accepted=request(json!({"v":7,"command":"search","query":"a","offset":offset,"instance_id":instance,"generation":previous})).await?;
                check(accepted["ok"]==true&&accepted["accepted"]==true,&mut actor_checks)?;
                current=state("ready").await?;
                check(current["state"]["offset"]==offset&&generation(&current)?>previous
                    &&current["state"]["tracks"][0]["uri"]==public_track(offset)?,&mut actor_checks)?;
            }
            // Return beyond retained history, including a fenced Previous to0.
            for offset in (0..240).step_by(20).rev(){
                let accepted=request(json!({"v":7,"command":"search","query":"a","offset":offset,"instance_id":instance,"generation":generation(&current)?})).await?;
                check(accepted["accepted"]==true,&mut actor_checks)?;
                current=state("ready").await?;
                check(current["state"]["offset"]==offset&&current["state"]["tracks"][0]["uri"]==public_track(offset)?,&mut actor_checks)?;
            }
            for bad in [
                json!({"v":7,"command":"search","query":"a","offset":20}),
                json!({"v":7,"command":"search","query":"a","offset":20,"instance_id":instance,"generation":original_generation}),
                json!({"v":7,"command":"search","query":"a","offset":60,"instance_id":instance,"generation":generation(&current)?}),
                json!({"v":7,"command":"search","query":"b","offset":20,"instance_id":instance,"generation":generation(&current)?}),
                json!({"v":7,"command":"search","query":"a","offset":20,"instance_id":"b".repeat(32),"generation":generation(&current)?}),
            ]{let rejected=request(bad).await?;check(rejected["ok"]==false&&rejected["accepted"]==false,&mut actor_checks)?;}
            check(request(json!({"v":7,"command":"search","query":"no-match","offset":0})).await?["accepted"]==true,&mut actor_checks)?;
            current=state("ready").await?;
            check(current["state"]["tracks"].as_array().is_some_and(Vec::is_empty)
                &&current["state"]["has_more"]==false&&current["state"]["paging_qualified"]==true,&mut actor_checks)?;
            check(request(json!({"v":7,"command":"search","query":"no-match","offset":20,"instance_id":instance,"generation":generation(&current)?})).await?["error"]=="catalog_terminal",&mut actor_checks)?;
            // Library switches discard query cursors; late search navigation
            // cannot reuse the newly published collection generation.
            check(request(json!({"v":7,"command":"saved_tracks","offset":0})).await?["accepted"]==true,&mut actor_checks)?;
            current=state("ready").await?;
            check(current["state"]["query"]==""&&current["state"]["offset"]==0,&mut actor_checks)?;
            check(request(json!({"v":7,"command":"saved_tracks","offset":20,"instance_id":instance,"generation":generation(&current)?})).await?["accepted"]==true,&mut actor_checks)?;
            current=state("ready").await?;
            let selected=current["state"]["tracks"][2]["uri"].as_str().ok_or_else(fail)?.to_owned();
            check(selected==public_track(22)?,&mut actor_checks)?;
            let accepted=request(json!({"v":7,"command":"select","generation":generation(&current)?,"index":2})).await?;
            check(accepted["accepted"]==true,&mut actor_checks)?;
            let deadline=Instant::now()+Duration::from_secs(2);
            while fixture.lock().unwrap_or_else(|e|e.into_inner()).paging_selected.is_none(){
                if Instant::now()>deadline{return Err(fail());}tokio::time::sleep(Duration::from_millis(5)).await;}
            check(fixture.lock().unwrap_or_else(|e|e.into_inner()).paging_selected.as_ref()==Some(&(selected,2)),&mut actor_checks)?;
            let stopped=request(json!({"v":7,"command":"stop","instance_id":instance,"generation":0})).await?;
            check(stopped["ok"]==true&&stopped["accepted"]==true,&mut actor_checks)?;
            let deadline=Instant::now()+Duration::from_secs(2);
            loop{let status=request(json!({"v":7,"command":"status"})).await?;
                if status["state"]["busy"]==false&&status["state"]["load_queued"]==false{break;}
                if Instant::now()>deadline{return Err(fail());}tokio::time::sleep(Duration::from_millis(5)).await;}
            // Hold a real walker fetch, then service Stop and Logout through
            // the independent lane. Logout must drop the future before erase.
            fixture.lock().unwrap_or_else(|e|e.into_inner()).paging_delay=Duration::from_secs(2);
            check(request(json!({"v":7,"command":"search","query":"a","offset":0})).await?["accepted"]==true,&mut actor_checks)?;
            let status=request(json!({"v":7,"command":"status"})).await?;
            check(status["state"]["busy"]==true&&status["state"]["paging_qualified"]==false
                &&status["state"]["tracks"].as_array().is_some_and(Vec::is_empty),&mut actor_checks)?;
            let idle_stop=request(json!({"v":7,"command":"stop","instance_id":instance,"generation":0})).await?;
            check(idle_stop["ok"]==true&&idle_stop["accepted"]==false,&mut actor_checks)?;
            let begun=Instant::now();
            check(request(json!({"v":7,"command":"logout","instance_id":instance,"generation":0})).await?["accepted"]==true,&mut actor_checks)?;
            let out=state("signed_out").await?;
            check(begun.elapsed()<Duration::from_secs(1)&&out["state"]["grant_present"]==false
                &&out["state"]["paging_qualified"]==false&&out["state"]["offset"]==0
                &&out["state"]["tracks"].as_array().is_some_and(Vec::is_empty),&mut actor_checks)?;
            check(fs::read_dir(crate::service_config::vault_dir()).map_err(|_|fail())?.next().is_none(),&mut actor_checks)?;
            Ok::<_,Failure>(())
        };tokio::pin!(driver);
        let (result,early)=tokio::select!{result=&mut driver=>(result,None),result=&mut service=>(Err(fail()),Some(result))};
        stop.send_replace(true);
        let joined=if let Some(result)=early{result}else{service.await};
        (result,joined)
    };
    driver_result?;service_result?;
    check(!crate::service_config::catalog_socket().exists(),&mut actor_checks)?;
    let observed=counts.lock().unwrap_or_else(|e|e.into_inner());
    check(observed.authorize_requests==0&&observed.poll_requests==0&&observed.logout_completed,&mut actor_checks)?;
    drop(observed);
    queued_logout_checks(&mut actor_checks,false).await?;
    let checks=parser_checks.checked_add(actor_checks).ok_or_else(fail)?;
    Ok(json!({"event":"resident_catalog_paging_fixture_summary","success":true,"fixture_only":true,
        "checks":checks,"parser_walker_checks":parser_checks,"actor_checks":actor_checks,
        "history_capacity":catalog::paging::HISTORY,"sequential_rows_traversed":360,"deep_previous_replayed":true,
        "actual_actor_ipc":true,"later_page_select_admitted":true,"selection_future_stopped":true,
        "stop_during_catalog_quiescent_ack":true,"logout_during_fetch_cancelled":true,"owned_actor_joined":true,
        "queued_page_logout_reconciled_before_fetch":true,
        "generated_protobuf_contexts_and_metadata":true,"real_server_paging_qualified":false,
        "native_authentication_qualified":false,"decoded_pcm_qualified":false,"account_content_exposed":false,
        "credential_bytes_exposed":false,"pcm_files":false,"hardware_actions":0}))
}
