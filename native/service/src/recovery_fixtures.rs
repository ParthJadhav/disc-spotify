//! Generated credentials, IPC and PCM only. Never a Wi-Fi/Spotify/decoder/DAC test.
use super::*;
use std::{fs, io::{Read,Write}, os::unix::{fs::{MetadataExt,PermissionsExt},net::UnixListener}, path::PathBuf};

fn fail()->Failure {Failure::new("session_recovery_fixture",9)}
#[track_caller]
fn check(v:bool,checks:&mut u32)->Result<()> {
    if !v {
        librespot_core::disc_eprintln!("session recovery assertion failed at {}", std::panic::Location::caller());
        return Err(fail());
    }
    *checks=checks.checked_add(1).ok_or_else(fail)?;
    Ok(())
}
fn fingerprint()->Result<(u64,u64,i64,i64,u64)> {
    let p=crate::service_config::vault_dir().join("credentials.vault");
    let m=fs::symlink_metadata(p).map_err(|_|fail())?;
    Ok((m.dev(),m.ino(),m.mtime(),m.mtime_nsec(),m.len()))
}
fn seed()->Result<()> {
    // Refuse any existing credential/key: this entrypoint owns generated data only.
    if fs::read_dir(crate::service_config::vault_dir()).map_err(|_|fail())?.next().is_some(){return Err(fail());}
    let vault=Vault::open(crate::service_config::vault_dir()).map_err(|_|fail())?;
    if vault.save(&fixture_payload()).map_err(|_|fail())?!=Commit::Durable{return Err(fail());}
    Ok(())
}
fn erase_generated()->Result<()> {
    let vault=Vault::open_existing(crate::service_config::vault_dir()).map_err(|_|fail())?;
    if !vault.load(CLIENT,None,None).map_err(|_|fail())?.as_ref().is_some_and(fixture_valid){return Err(fail());}
    vault.remove().map_err(|_|fail())
}
pub(super) async fn request(value:Value)->Result<Value> {
    let exchange=async {
        let mut socket=UnixStream::connect(crate::service_config::catalog_socket()).await.map_err(|_|fail())?;
        let mut bytes=serde_json::to_vec(&value).map_err(|_|fail())?;bytes.push(b'\n');
        socket.write_all(&bytes).await.map_err(|_|fail())?;
        let mut response=Vec::new();
        loop {let mut b=[0];if socket.read(&mut b).await.map_err(|_|fail())?!=1{return Err(fail());}if b[0]==b'\n'{break;}if response.len()>=8191{return Err(fail());}response.push(b[0]);}
        serde_json::from_slice(&response).map_err(|_|fail())
    };
    tokio::time::timeout(Duration::from_secs(1),exchange).await.map_err(|_|fail())?
}
async fn wait_state(phase:&str)->Result<Value> {
    let deadline=Instant::now()+Duration::from_secs(12);
    loop {
        if let Ok(value)=request(json!({"v":7,"command":"status"})).await {
            if value.pointer("/state/phase").and_then(Value::as_str)==Some(phase){return Ok(value);}
        }
        if Instant::now()>deadline{librespot_core::disc_eprintln!("timeout waiting for {}",phase);return Err(fail());}
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}
async fn info()->Result<String> {
    let deadline=Instant::now()+Duration::from_secs(3);
    loop {if let Ok(v)=request(json!({"v":7,"command":"info"})).await {if let Some(id)=v.pointer("/info/instance_id").and_then(Value::as_str){return Ok(id.into());}}
        if Instant::now()>deadline{return Err(fail());}tokio::time::sleep(Duration::from_millis(10)).await;}
}
// Both the retiring and replacement epochs can report "recovering".
// Wait for the replacement to enter backoff before addressing its socket.
async fn wait_backoff(fixture: &Arc<Mutex<epoch_recovery::Fixture>>) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(3);
    while fixture.lock().unwrap_or_else(|e| e.into_inner()).backoffs == 0 {
        if Instant::now() > deadline {
            return Err(fail());
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    Ok(())
}
async fn control(kind:&str,instance:&str,generation:u64)->Result<Value> {
    request(json!({"v":7,"command":kind,"instance_id":instance,"generation":generation})).await
}
fn invalidate(fixture:&Arc<Mutex<epoch_recovery::Fixture>>)->Result<()> {
    fixture.lock().unwrap_or_else(|e|e.into_inner()).active.as_ref().ok_or_else(fail)?.shutdown();Ok(())
}
fn terminate_self()->Result<()> {
    if unsafe{libc::kill(libc::getpid(),libc::SIGTERM)}!=0{return Err(fail());}Ok(())
}
#[derive(Default)]
struct HelperFacts {data:u32,stop:u32,first_ack_after_invalidation:bool,disconnected:bool}
struct Helper {
    path:PathBuf,
    thread:Option<std::thread::JoinHandle<std::io::Result<()>>>,
    facts:Arc<Mutex<HelperFacts>>,
    allow_data:std::sync::mpsc::SyncSender<()>,
}
impl Helper {
    fn start(fixture:Arc<Mutex<epoch_recovery::Fixture>>,bad_stop:bool)->Result<Self> {
        let path=PathBuf::from("/private/recovery-audio.sock");
        let listener=UnixListener::bind(&path).map_err(|_|fail())?;
        fs::set_permissions(&path,fs::Permissions::from_mode(0o600)).map_err(|_|fail())?;
        fixture.lock().unwrap_or_else(|e|e.into_inner()).helper_path=Some(path.clone());
        fixture.lock().unwrap_or_else(|e|e.into_inner()).start_pcm=true;
        let facts=Arc::new(Mutex::new(HelperFacts::default()));let observed=facts.clone();
        let (allow_data, observed_session) = std::sync::mpsc::sync_channel(1);
        let thread=std::thread::spawn(move||->std::io::Result<()> {
            listener.set_nonblocking(true)?;let deadline=std::time::Instant::now()+Duration::from_secs(5);
            let mut socket=loop {match listener.accept(){Ok((s,_))=>break s,Err(e) if e.kind()==std::io::ErrorKind::WouldBlock=>{if std::time::Instant::now()>deadline{return Err(std::io::ErrorKind::TimedOut.into());}std::thread::sleep(Duration::from_millis(2));},Err(e)=>return Err(e)}};
            socket.set_read_timeout(Some(Duration::from_secs(2)))?;socket.set_write_timeout(Some(Duration::from_secs(2)))?;
            loop {
                let mut h=[0u8;12];socket.read_exact(&mut h)?;let op=h[5];let length=u32::from_le_bytes(h[8..].try_into().unwrap()) as usize;
                if h[..5]!=*b"DSCP\x02"||h[6..8]!=[0,0]||length>4096{return Err(std::io::ErrorKind::InvalidData.into());}
                let mut payload=vec![0u8;length];socket.read_exact(&mut payload)?;
                match op {
                    crate::audio_transport::START if payload==[0x44,0xac,0,0,2,0,1,0]=>{
                        // DATA invalidates the session. Hold START until the driver has
                        // captured the original instance, before the DATA deadline runs.
                        observed_session.recv_timeout(Duration::from_secs(4))
                            .map_err(|_| std::io::ErrorKind::TimedOut)?;
                    },
                    crate::audio_transport::DATA if length==4096=>{
                        let f=fixture.lock().unwrap_or_else(|e|e.into_inner());
                        let failed=f.latch_invalid_failure;
                        let output=f.pcm_packet.as_ref().ok_or(std::io::ErrorKind::InvalidData)?.0.clone();
                        f.active.as_ref().ok_or(std::io::ErrorKind::InvalidData)?.shutdown();drop(f);
                        observed.lock().unwrap_or_else(|e|e.into_inner()).data+=1;
                        // A latched output failure closes the transport without
                        // accepting the pending packet or sending a clean STOP.
                        if failed {
                            if socket.read(&mut [0u8;1])? != 0 {
                                return Err(std::io::ErrorKind::InvalidData.into());
                            }
                            observed.lock().unwrap_or_else(|e|e.into_inner()).disconnected=true;
                            return Ok(());
                        }
                        output.wait_for_interrupt_fixture(Duration::from_millis(700))
                            .map_err(|_| std::io::ErrorKind::TimedOut)?;
                        socket.write_all(&crate::audio_transport::header(op|0x80,0))?;
                        observed.lock().unwrap_or_else(|e|e.into_inner()).first_ack_after_invalidation=true;
                        continue;
                    }
                    crate::audio_transport::STOP if length==0=>{
                        if bad_stop {socket.write_all(&crate::audio_transport::header(crate::audio_transport::FLUSH|0x80,0))?;return Ok(());}
                        socket.write_all(&crate::audio_transport::header(op|0x80,0))?;
                        observed.lock().unwrap_or_else(|e|e.into_inner()).stop+=1;return Ok(());
                    }
                    _=>return Err(std::io::ErrorKind::InvalidData.into()),
                }
                socket.write_all(&crate::audio_transport::header(op|0x80,0))?;
            }
        });
        Ok(Self{path,thread:Some(thread),facts,allow_data})
    }
    fn join(&mut self)->Result<()> {
        self.thread.take().ok_or_else(fail)?.join().map_err(|_|fail())?.map_err(|_|fail())?;
        fs::remove_file(&self.path).map_err(|_|fail())?;Ok(())
    }
}
impl Drop for Helper {
    fn drop(&mut self){if let Some(thread)=self.thread.take(){let _=thread.join();}let _=fs::remove_file(&self.path);}
}

pub(super) async fn checks()->Result<Value> {
    host_only(true)?;
    let mut checks=0;let mut cases=Vec::new();
    for case in ["idle","catalog_pending","helper_inflight","failed_old_player","logout_cutover","logout_backoff","signal_backoff","signal_erase","logout_before_signal","logout_during_signal","startup_network","credential_refusal","helper_refusal","uncertain_commit","accept_owned_fs"] {
        librespot_core::disc_eprintln!("recovery case {}",case);
        seed()?;
        let seeded=fingerprint()?;
        let fixture=Arc::new(Mutex::new(epoch_recovery::Fixture::default()));
        if case=="failed_old_player" {fixture.lock().unwrap_or_else(|e|e.into_inner()).latch_invalid_failure=true;}
        if case=="startup_network" {fixture.lock().unwrap_or_else(|e|e.into_inner()).transient_failures=1;}
        if case=="credential_refusal" {fixture.lock().unwrap_or_else(|e|e.into_inner()).refuse=true;}
        if case=="uncertain_commit" {fixture.lock().unwrap_or_else(|e|e.into_inner()).uncertain_commit=true;}
        if case=="logout_cutover" {fixture.lock().unwrap_or_else(|e|e.into_inner()).invalidate_on_logout=true;}
        if case=="signal_erase" {fixture.lock().unwrap_or_else(|e|e.into_inner()).signal_erase=true;}
        if matches!(case,"logout_before_signal"|"logout_during_signal") {
            let mut f=fixture.lock().unwrap_or_else(|e|e.into_inner());f.hold_shutdown=true;f.signal_on_logout=case=="logout_before_signal";
        }
        if case=="accept_owned_fs" {fixture.lock().unwrap_or_else(|e|e.into_inner()).accept_error=true;}
        let mut helper=if matches!(case,"helper_inflight"|"helper_refusal"|"failed_old_player"){Some(Helper::start(fixture.clone(),case=="helper_refusal")?)}else{None};
        let counts=Arc::new(Mutex::new(Stats::default()));
        let (driver_result,service_result)={
        // Drop both pinned futures (and the driver's exclusive counter borrow)
        // before post-join assertions reconcile their returned observations.
        let service=run_persistent(counts.clone(),Some(fixture.clone()));tokio::pin!(service);
        let driver=async {
            if matches!(case,"uncertain_commit"|"accept_owned_fs") {return Ok::<_,Failure>(json!({"case":case,"failure_expected":true}));}
            if case=="credential_refusal" {
                let legacy=wait_state("signed_out").await?;
                check(legacy["state"]["error"].is_null(),&mut checks)?;
                let status=request(json!({"v":8,"command":"status","auth_reason":1})).await?;
                check(status["state"]["error"]=="credentials_refused",&mut checks)?;
                let current=info().await?;check(control("logout",&current,0).await?["accepted"]==true,&mut checks)?;
                let deadline=Instant::now()+Duration::from_secs(3);
                while fs::read_dir(crate::service_config::vault_dir()).map_err(|_|fail())?.next().is_some() {
                    if Instant::now()>deadline{return Err(fail());}tokio::time::sleep(Duration::from_millis(5)).await;
                }
                return Ok(json!({"case":case,"signed_out_recovery":true,"logout_erased":true}));
            }
            if case=="startup_network" {
                wait_state("recovering").await?;
                wait_backoff(&fixture).await?;
                check(fingerprint()?==seeded,&mut checks)?;
            }
            let first=wait_state("signed_in").await?;let original=info().await?;
            check(first.pointer("/state/playback/phase").and_then(Value::as_str)==Some("idle"),&mut checks)?;
            let before=fingerprint()?;
            if matches!(case,"logout_before_signal"|"logout_during_signal") {
                fixture.lock().unwrap_or_else(|e|e.into_inner()).shutdown_vault=Some(before);
                if case=="logout_before_signal" {
                    let accepted=control("logout",&original,0).await?;
                    check(accepted["ok"]==true&&accepted["accepted"]==true,&mut checks)?;
                } else {terminate_self()?;}
                let deadline=Instant::now()+Duration::from_secs(2);
                while !fixture.lock().unwrap_or_else(|e|e.into_inner()).shutdown_fenced {
                    if Instant::now()>deadline{return Err(fail());}tokio::time::sleep(Duration::from_millis(2)).await;
                }
                check(info().await?==original,&mut checks)?;
                check(request(json!({"v":7,"command":"status"})).await?["ok"]==true,&mut checks)?;
                for command in ["logout","stop"] {
                    let rejected=control(command,&original,0).await?;
                    check(rejected["ok"]==false&&rejected["accepted"]==false&&rejected["error"]=="busy",&mut checks)?;
                }
                let rejected=request(json!({"v":7,"command":"authorize","instance_id":original})).await?;
                check(rejected["ok"]==false&&rejected["accepted"]==false&&rejected["error"]=="busy",&mut checks)?;
                check(fingerprint()?==before,&mut checks)?;
                return Ok(json!({"case":case,"actual_ipc":true,"shutdown_admission_fenced":true,"reads_during_join":true,"logout_accepted_before_signal":case=="logout_before_signal","logout_rejected_after_fence":true}));
            }
            if case=="startup_network" {
                check(fixture.lock().unwrap_or_else(|e|e.into_inner()).attempts==2,&mut checks)?;
            } else if let Some(helper)=&helper {
                check(fixture.lock().unwrap_or_else(|e|e.into_inner()).sessions==1,&mut checks)?;
                helper.allow_data.send(()).map_err(|_|fail())?;
            } else {
                if case=="catalog_pending" {let response=request(json!({"v":7,"command":"search","query":"a","offset":0})).await?;check(response["accepted"]==true,&mut checks)?;}
                if case=="logout_cutover" {let response=control("logout",&original,0).await?;check(response["accepted"]==true,&mut checks)?;}
                invalidate(&fixture)?;
            }
            if case=="helper_refusal" {
                let deadline=Instant::now()+Duration::from_secs(5);
                while fixture.lock().unwrap_or_else(|e|e.into_inner()).sessions<2 {if Instant::now()>deadline{return Err(fail());}tokio::time::sleep(Duration::from_millis(5)).await;}
                let status=wait_state("signed_in").await?;check(status["state"]["playback"]["failed"]==true,&mut checks)?;
                return Ok(json!({"case":case,"helper_ack_refusal_contained":true}));
            }
            if matches!(case, "signal_erase" | "logout_backoff" | "signal_backoff") {
                wait_backoff(&fixture).await?;
                let current = info().await?;
                check(current != original, &mut checks)?;
                let recovery = wait_state("recovering").await?;
                if case == "signal_backoff" {
                    check(fingerprint()? == before, &mut checks)?;
                } else {
                    let generation = recovery.pointer("/state/playback/generation")
                        .and_then(Value::as_u64).ok_or_else(fail)?;
                    let reply = control("logout", &current, generation).await?;
                    check(reply["ok"] == true && reply["accepted"] == true, &mut checks)?;
                    if case == "signal_erase" {
                        return Ok(json!({"case":case,"actual_ipc":true,"signal_from_owned_erase":true}));
                    }
                }
            }
            if matches!(case,"logout_cutover"|"logout_backoff") {
                let signedout=wait_state("signed_out").await?;
                check(!signedout["state"]["grant_present"].as_bool().ok_or_else(fail)?,&mut checks)?;
                check(fs::read_dir(crate::service_config::vault_dir()).map_err(|_|fail())?.next().is_none(),&mut checks)?;
            } else if !matches!(case, "startup_network" | "signal_backoff") {
                let recovery=wait_state("recovering").await?;
                check(recovery["state"]["error"].is_null()&&recovery["state"]["tracks"].as_array().is_some_and(Vec::is_empty),&mut checks)?;
                let deadline=Instant::now()+Duration::from_secs(4);let mut current=info().await?;
                while current==original {if Instant::now()>deadline{return Err(fail());}tokio::time::sleep(Duration::from_millis(5)).await;current=info().await?;}
                check(control("stop",&original,0).await?["error"]=="stale_instance",&mut checks)?;
                let state=request(json!({"v":7,"command":"status"})).await?;
                // The failed-player latch is published during the old owner's join.
                // Check the replacement instance, not the first cutover snapshot.
                if case=="failed_old_player" {check(state["state"]["playback"]["failed"]==true,&mut checks)?;}
                if state["state"]["phase"]=="recovering" {
                    let stopped=control("stop",&current,0).await?;
                    check(stopped["accepted"]==true && stopped["state"]["playback"]["phase"]=="stopped"
                        && stopped["state"]["playback"]["sink_running"]==false,&mut checks)?;
                    check(fingerprint()?==before,&mut checks)?;
                } else {return Err(fail());}
                let restored=wait_state("signed_in").await?;
                check(restored["state"]["playback"]["phase"]=="idle"&&restored["state"]["tracks"].as_array().is_some_and(Vec::is_empty),&mut checks)?;
                check(fixture.lock().unwrap_or_else(|e|e.into_inner()).joins==1,&mut checks)?;
            }
            check(counts.lock().unwrap_or_else(|e|e.into_inner()).authorize_requests==0,&mut checks)?;
            Ok(json!({"case":case,"actual_ipc":true,"synthetic_session_invalidation":case!="startup_network","no_replay":true}))
        };
        tokio::pin!(driver);
        if matches!(case,"uncertain_commit"|"accept_owned_fs"|"signal_erase"|"logout_before_signal"|"logout_during_signal") {
            let (driver_result,service_result)=tokio::join!(&mut driver,tokio::time::timeout(Duration::from_secs(8),&mut service));
            (driver_result,service_result.map_err(|_|fail())?)
        } else {
            let (result,early)=tokio::select!{result=&mut driver=>(result,None),result=&mut service=>(Err(fail()),Some(result))};
            let ended=if let Some(result)=early {result}else{terminate_self()?;service.await};(result,ended)
        }
        };
        let metadata=driver_result?;
        if case=="uncertain_commit" {check(service_result.as_ref().is_err_and(|e|e.phase=="enrollment_vault"&&e.kind==13),&mut checks)?;}
        else if case=="accept_owned_fs" {
            check(service_result.as_ref().is_err_and(|e|e.phase=="enrollment"&&e.kind==13),&mut checks)?;
            let f=fixture.lock().unwrap_or_else(|e|e.into_inner());check(f.fs_started&&f.fs_finished&&f.attempts==1,&mut checks)?;
        }
        else {service_result?;}
        if matches!(case,"credential_refusal"|"uncertain_commit") {
            check(fixture.lock().unwrap_or_else(|e|e.into_inner()).attempts==1,&mut checks)?;
        }
        if let Some(helper)=helper.as_mut() {
            helper.join()?;let facts=helper.facts.lock().unwrap_or_else(|e|e.into_inner());
            let failed=case=="failed_old_player";
            check(facts.data==1 && facts.disconnected==failed && facts.first_ack_after_invalidation!=failed,&mut checks)?;
            check(facts.stop==u32::from(case=="helper_inflight"),&mut checks)?;
            if matches!(case,"helper_inflight"|"failed_old_player") {
                check(fixture.lock().unwrap_or_else(|e|e.into_inner()).joined_samples==Some(if failed {0}else{2048}),&mut checks)?;
            }
        }
        if case=="signal_erase" {
            let f=fixture.lock().unwrap_or_else(|e|e.into_inner());check(f.erase_started&&f.erase_finished&&f.sessions==1,&mut checks)?;
            check(fs::read_dir(crate::service_config::vault_dir()).map_err(|_|fail())?.next().is_none(),&mut checks)?;
        }
        if matches!(case,"logout_before_signal"|"logout_during_signal") {
            let f=fixture.lock().unwrap_or_else(|e|e.into_inner());check(f.shutdown_fenced&&f.sessions==1,&mut checks)?;
            check(counts.lock().unwrap_or_else(|e|e.into_inner()).logout_completed==(case=="logout_before_signal"),&mut checks)?;
            if case=="logout_before_signal" {
                check(fs::read_dir(crate::service_config::vault_dir()).map_err(|_|fail())?.next().is_none(),&mut checks)?;
            } else {check(Some(fingerprint()?)==f.shutdown_vault,&mut checks)?;}
        }
        if !matches!(case,"credential_refusal"|"logout_cutover"|"logout_backoff"|"signal_erase"|"logout_before_signal") {erase_generated()?;}
        check(!crate::service_config::catalog_socket().exists(),&mut checks)?;
        cases.push(metadata);
    }
    let legal=Failure::core("login5",librespot_core::http_client::HttpClientError::StatusCode(hyper::StatusCode::UNAVAILABLE_FOR_LEGAL_REASONS).into());
    check(legal.kind==14&&!epoch_recovery::retryable(&legal),&mut checks)?;
    check(!epoch_recovery::retryable(&Failure::new("audio_key",14)),&mut checks)?;
    check(epoch_recovery::next_delay(Duration::from_secs(16)).0==Duration::from_secs(30),&mut checks)?;
    Ok(json!({"event":"resident_session_recovery_fixture_summary","success":true,"fixture_only":true,"production_recovery_path_exercised":true,"case_count":cases.len(),"cases":cases,"checks":checks,"actual_session_constructors":true,"actual_native_owner_join":true,"actual_helper_data_stop_ack":true,"native_authentication_qualified":false,"decoded_pcm_qualified":false,"wifi_reconnection_qualified":false,"hardware_actions":0,"credential_bytes_exposed":false,"pcm_files":false}))
}
