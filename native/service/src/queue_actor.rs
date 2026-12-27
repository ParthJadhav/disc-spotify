//! Native actor integration. No second player/task; private queue/current metadata.
use super::*;
#[path="queue.rs"]
pub mod model;
use catalog::queue_provider::{FetchBudget, QueueContext};

#[derive(Clone)]
pub struct QueueState {
    pub enabled:bool,pub save_forbidden:bool,pub skipped:u32,epoch:u64,owner:Option<Owner>,pub error:Option<&'static str>,
    boundary:Option<Box<Boundary>>,   // boxed: QueueState is copied through large recovery futures
    // An accepted Select of another row: until it seeds a new queue (or a later queue step or Stop
    // supersedes it), this queue neither progresses nor is restored by session recovery.
    selected:bool,
}
#[derive(Clone)]
struct Owner {model:model::Queue,context:QueueContext,current:Row,saved:Option<bool>}
// A natural track end whose next load has not started (yet): the next occurrence made current for a
// session recovery to load from 0, or None when it needs a provider page. Cleared by a started load,
// Select, manual step, Stop/Logout or a non-network failure.
#[derive(Clone)]
struct Boundary {next:Option<Owner>,generation:u64,at:Instant}
impl QueueState {
    pub fn new()->Self {Self{enabled:std::env::var("DISC_SPOTIFY_QUEUE").as_deref()==Ok("1"),save_forbidden:false,skipped:0,epoch:0,owner:None,error:None,boundary:None,selected:false}}
    pub fn same_resume_state(&self,other:&Self)->bool {
        self.enabled==other.enabled && self.save_forbidden==other.save_forbidden && self.skipped==other.skipped && self.error==other.error
            && match (&self.owner,&other.owner) {
                (Some(a),Some(b))=>a.model.view()==b.model.view() && a.model.serial()==b.model.serial() && a.saved==b.saved,
                (None,None)=>true,_=>false,
            }
    }
    pub fn reset(&mut self) {self.owner=None;self.error=None;self.skipped=0;self.boundary=None;self.selected=false;}
    pub fn session_reset(&mut self) {self.reset();self.save_forbidden=false;}
    pub fn user_action(&mut self) {self.skipped=0;if self.error==Some("track_unavailable"){self.error=None;}}
    pub fn disarm(&mut self) {self.boundary=None;self.selected=false;if let Some(owner)=&mut self.owner{owner.model.disarm();}}
    pub fn select_admitted(&mut self) {self.boundary=None;self.selected=true;}
    pub fn selected(&self)->bool {self.selected}
    #[cfg(test)]
    pub fn age_boundary(&mut self,by:std::time::Duration) {if let Some(b)=&mut self.boundary {b.at-=by;}}
    #[cfg(test)]
    pub fn has_boundary(&self)->bool {self.boundary.is_some()}
    pub fn failed(&mut self,error:&'static str) {if let Some(owner)=&mut self.owner{owner.model.failed();self.error=Some(error);}}
}
pub fn resumable(state:&State,view:PlaybackView)->Option<()> {
    let owner=state.queue.owner.as_ref()?;
    if !state.queue.enabled || state.queue.selected || !matches!(view.phase,"playing"|"paused") || view.failed
        || view.load_pending || view.control_pending || state.control_queued || state.load_queued || state.work==WorkKind::Select
        || owner.model.healthy(playback(view)).is_err() {return None;}
    Some(())
}
pub fn resume_uri(queue:&QueueState)->Option<&str> {Some(queue.owner.as_ref()?.model.current())}
fn advanced(model:&model::Queue,context:&QueueContext,ticket:model::Ticket)->Option<Owner> {
    let model=model.boundary(ticket).ok()?;
    let current=context.row(model.current())?.into();
    Some(Owner{model,context:context.clone(),current,saved:None})
}
/// A track boundary inside an outage, for session recovery: Ok((view, queue, track end)) restores the
/// queue's next occurrence from 0; Err(view) when it cannot continue offline (needs a page fetch) and must
/// surface as failed rather than idle. The stored boundary of an admitted natural step is used first, else
/// an unconsumed natural completion of the current Player (the session failed before the step ran).
pub fn boundary_resume(state:&State,view:PlaybackView)->Option<std::result::Result<(PlaybackView,QueueState,Instant),PlaybackView>> {
    if !state.queue.enabled || state.control_queued {return None;}
    let fresh;
    let boundary=match &state.queue.boundary {
        Some(boundary)=>boundary.as_ref(),
        None=>{
            // Never against a newer explicit intent: an accepted Select (or a queued load) owns what plays next.
            if state.queue.selected || state.load_queued || state.work==WorkKind::Select {return None;}
            let owner=state.queue.owner.as_ref()?;
            let completion=completion(&state.playback_handle.as_ref()?.completion_snapshot().ok()?);
            let mut model=owner.model.clone();
            let ticket=model.natural(playback(view),completion).ok()?;
            fresh=Boundary{next:advanced(&model,&owner.context,ticket),generation:view.generation,at:Instant::now()};
            &fresh
        }
    };
    let generation=boundary.generation.max(view.generation);
    let Some(next)=&boundary.next else {
        return Some(Err(PlaybackView{phase:"failed",failed:true,generation,..Default::default()}));
    };
    let restored=PlaybackView{phase:"playing",generation,duration_ms:next.current.duration_ms,..Default::default()};
    let mut queue=state.queue.clone();queue.owner=Some(next.clone());queue.boundary=None;queue.error=None;
    Some(Ok((restored,queue,boundary.at)))
}
pub fn restored(queue:&mut QueueState,generation:u64)->Result<()> {
    queue.owner.as_mut().ok_or_else(||Failure::new("queue_stale",9))?.model.restored(generation)
        .map_err(|_|Failure::new("queue_stale",9))
}
fn playback(view:PlaybackView)->model::Playback {
    use model::Phase;
    model::Playback{generation:view.generation,phase:match view.phase {
        "idle"=>Phase::Idle,"loading"=>Phase::Loading,"playing"=>Phase::Playing,"paused"=>Phase::Paused,
        "stopped"=>Phase::Stopped,"ended"=>Phase::Ended,_=>Phase::Closed},failed:view.failed,
        sink_running:view.sink_running,load_pending:view.load_pending,control_pending:view.control_pending}
}
fn error(error:model::Error)->&'static str {match error {
    model::Error::Busy=>"busy",model::Error::Stale=>"stale_playback",model::Error::Failed=>"playback_failed",
    model::Error::Overflow=>"queue_limit",_=>"queue_unavailable",
}}
pub fn reply(request:&Request,state:&State)->Value {
    let result=request.validate();
    let mut view=json!({"schema":1,"enabled":state.queue.enabled,"instance_id":state.instance,
        "epoch":0,"kind":"none","generation":0,"pending":false,"auto_enabled":false,
        "can_next":false,"can_previous":false,"error":state.queue.error,"current":null,
        "saved":null,"shuffle":false,"repeat":"off","skipped":state.queue.skipped});
    if let Some(owner)=&state.queue.owner {
        let q=owner.model.view();
        let healthy=!q.failed&&!state.playback.failed&&!q.pending&&!state.control_queued
            &&!state.busy&&!state.playback.control_pending&&!state.playback.load_pending;
        view["epoch"]=q.epoch.into();view["generation"]=q.playback_generation.into();
        view["kind"]=match q.kind {model::Kind::Playlist=>"playlist",model::Kind::Album=>"album",model::Kind::Liked=>"liked",model::Kind::Radio=>"radio"}.into();
        view["pending"]=q.pending.into();view["auto_enabled"]=q.auto_enabled.into();
        view["can_next"]=(q.can_next&&healthy).into();view["can_previous"]=(q.can_previous&&healthy).into();
        view["saved"]=owner.saved.into();view["shuffle"]=q.shuffle.into();view["repeat"]=serde_json::to_value(q.repeat).unwrap();
        view["current"]=json!({"title":owner.current.title,"artist":owner.current.artist,"duration_ms":owner.current.duration_ms});
    }
    json!({"v":7,"ok":result.is_ok(),"accepted":false,"error":result.err(),"queue":if result.is_ok(){view}else{Value::Null}})
}
pub fn admit(request:&Request,state:&mut State,jobs:&mpsc::Sender<Job>)->std::result::Result<bool,&'static str> {
    if !state.queue.enabled{return Err("queue_disabled");}
    if request.instance_id.as_deref()!=Some(state.instance.as_str()){return Err("stale_instance");}
    if request.generation!=Some(state.playback.generation){return Err("stale_playback");}
    if !state.grant_present||!state.playback_enabled{return Err("playback_unqualified");}
    if state.busy||state.control_queued||state.work!=WorkKind::None{return Err("busy");}
    let owner=state.queue.owner.as_mut().ok_or("queue_unavailable")?;
    let mut next=owner.model.clone();
    let direction=if request.command==Command::Next{model::Direction::Next}else{model::Direction::Previous};
    let ticket=next.manual(direction,playback(state.playback)).map_err(error)?;
    jobs.try_send(Job::QueueStep(ticket)).map_err(|_|"busy")?;
    // The step's target is the new intent: an outage during its load restores it (not the track left).
    let target=advanced(&next,&owner.context,ticket);
    owner.model=next;state.queue.selected=false;state.last_active=None;
    state.queue.boundary=Some(Box::new(Boundary{next:target,generation:state.playback.generation,at:Instant::now()}));
    state.queue.user_action();state.busy=true;state.load_queued=true;state.work=WorkKind::Select;
    state.jobs=state.jobs.saturating_add(1);Ok(true)
}
// Settings and collection writes are fenced by PLAYBACK identity, never browser identity.
pub fn setting(request:&Request,state:&mut State,jobs:&mpsc::Sender<Job>)->std::result::Result<bool,&'static str> {
    if request.instance_id.as_deref()!=Some(state.instance.as_str()){return Err("stale_instance");}
    if request.generation!=Some(state.playback.generation){return Err("stale_playback");}
    if !state.queue.enabled{return Err("queue_disabled");}
    if !state.grant_present||!state.playback_enabled{return Err("playback_unqualified");}
    if state.busy||state.control_queued||state.work!=WorkKind::None{return Err("busy");}
    let owner=state.queue.owner.as_mut().ok_or("queue_unavailable")?;
    owner.model.healthy(playback(state.playback)).map_err(error)?;
    if request.command==Command::Save {
        if state.queue.save_forbidden {return Err("save_forbidden");}
        jobs.try_send(Job::Save{generation:state.playback.generation,uri:owner.model.current().into(),saved:request.saved.unwrap()}).map_err(|_|"busy")?;
        owner.saved=None;state.queue.user_action();state.queue.error=None;state.busy=true;state.work=WorkKind::Catalog;
        state.jobs=state.jobs.saturating_add(1);return Ok(true);
    }
    let mut next=owner.model.clone();
    next.settings(playback(state.playback),request.on,request.mode).map_err(error)?;
    owner.model=next;state.queue.user_action();Ok(true)
}
pub fn save_finished(state:&Shared,generation:u64,uri:&str,saved:bool,result:&Result<Operation<()>>) {
    let mut state=state.lock().unwrap_or_else(|e|e.into_inner());
    if state.mutations_closed||state.playback.generation!=generation{return;}
    let Some(owner)=state.queue.owner.as_mut().filter(|o|o.model.view().playback_generation==generation&&o.model.current()==uri) else{return;};
    match result {
        Ok(Operation::Complete(()))=>{owner.saved=Some(saved);state.queue.error=None;},
        Err(failure)=>{owner.saved=None;
            if failure.phase=="collection_forbidden" {state.queue.save_forbidden=true;}
            state.queue.error=Some(match failure.phase {"collection_forbidden"=>"save_forbidden","collection_unconfirmed"=>"save_unconfirmed",_=>"save_unavailable"});},
        _=>{},
    }
}
fn completion(completion:&CompletionView)->model::Completion {
    model::Completion{generation:completion.generation,exhausted:completion.reason=="decoder_exhausted",
        terminal:completion.terminal_observed,failed:completion.failed,sink_ack:completion.sink_stop_ack,
        helper_ack:completion.helper_stop_ack,samples:completion.pcm_samples}
}
pub fn natural(state:&Shared,inside_catalog:bool)->Option<model::Ticket> {
    let mut state=state.lock().unwrap_or_else(|e|e.into_inner());state.refresh();
    if !state.queue.enabled||state.control_queued||state.mutations_closed||!state.grant_present
        ||(if inside_catalog {state.work!=WorkKind::Catalog}else{state.busy||state.work!=WorkKind::None}) {return None;}
    let completion=completion(&state.playback_handle.as_ref()?.completion_snapshot().ok()?);
    let ticket=reserve_natural(&mut state,completion)?;
    state.load_queued=true;
    if !inside_catalog {state.busy=true;state.work=WorkKind::Select;}
    Some(ticket)
}
/// Reserve the natural step once and remember its boundary (the step's load may fail inside an outage).
pub fn reserve_natural(state:&mut State,completion:model::Completion)->Option<model::Ticket> {
    // An accepted Select owns what plays next: the old queue does not progress under it.
    if state.queue.selected {return None;}
    let observed=playback(state.playback);
    let owner=state.queue.owner.as_mut()?;
    let ticket=owner.model.natural(observed,completion).ok()?;
    let next=advanced(&owner.model,&owner.context,ticket);
    state.queue.boundary=Some(Box::new(Boundary{next,generation:observed.generation,at:Instant::now()}));
    Some(ticket)
}
pub fn rearm_restored_art(state:&mut State,before:u64) {
    if let Some(owner)=&state.queue.owner {state.artwork.selected(owner.current.art,before);}
}
pub fn rearm_selection_art(state:&mut State,index:u8,generation:u64)->Result<()> {
    let pair=state.tracks.get(index as usize).ok_or_else(||Failure::new("queue_context",9))?.art;
    state.artwork.selected(pair,generation);Ok(())
}
pub fn seed(state:&mut State,index:u8,browser:Option<&catalog::library_browser::Browser>,pager:Option<&catalog::paging::Pager>)->Result<()> {
    if !state.queue.enabled{return Ok(());}
    let selected=state.tracks.get(index as usize).cloned().ok_or_else(||Failure::new("queue_context",9))?;
    // Search needs just its seed. Filtered Liked Songs already owns its rows.
    let page_rows = || state.tracks.iter().map(|r| catalog::CatalogRow {
        art: r.art, uri: r.uri.clone(), title: r.title.clone(), artist: r.artist.clone(),
        duration_ms: r.duration_ms,
    }).collect();
    let filtered=browser.map(|b|b.filtered_liked(index)).transpose()?.flatten();
    let (kind,context,items,chosen)=if let Some((rows,tail,position))=filtered {
        let (context,items,chosen)=QueueContext::filtered_liked(rows,tail,position)?;
        (model::Kind::Liked,context,items,chosen)
    } else if let Some(browser)=browser.filter(|b| matches!(b.view().view,"playlist"|"album")) {
        let kind=match browser.view().view {"playlist"=>model::Kind::Playlist,"album"=>model::Kind::Album,_=>return Err(Failure::new("queue_context",9))};
        (kind,QueueContext::library(browser,page_rows())?,state.tracks.iter().map(|r|r.uri.clone()).collect(),index as usize)
    } else if browser.is_none() && (state.paging_root==Some(catalog::paging::Root::Collection)||state.query.is_empty()) {
        (model::Kind::Liked,QueueContext::liked(pager,page_rows()),state.tracks.iter().map(|r|r.uri.clone()).collect(),index as usize)
    } else {
        let row=catalog::CatalogRow{art:selected.art,uri:selected.uri.clone(),title:selected.title.clone(),artist:selected.artist.clone(),duration_ms:selected.duration_ms};
        (model::Kind::Radio,QueueContext::radio(selected.uri.clone(),row)?,vec![selected.uri.clone()],0)
    };
    let epoch=state.queue.epoch.checked_add(1).ok_or_else(||Failure::new("queue_limit",8))?;
    let model=model::Queue::new(epoch,kind,items,chosen,context.more(),state.playback.generation).map_err(|_|Failure::new("queue_context",9))?;
    state.queue.epoch=epoch;state.queue.error=None;state.queue.boundary=None;state.queue.selected=false;state.queue.owner=Some(Owner{model,context,current:selected,saved:None});
    if let Some(c)=&state.recovery_context {c.playback_started();}
    Ok(())
}
pub fn membership(state:&mut State,generation:u64,saved:Option<bool>) {
    if let Some(owner)=state.queue.owner.as_mut().filter(|o|o.model.view().playback_generation==generation){owner.saved=saved;}
}
// Called only for preflight track_unavailable, before any new Player generation.
fn skip_unavailable(state:&Shared,fence:model::Ticket,next:&mut model::Queue,pending:model::Ticket,consecutive:&mut u8,context:&QueueContext)->Result<model::Ticket> {
    *consecutive+=1;
    {let mut status=state.lock().unwrap_or_else(|e|e.into_inner());
        if status.mutations_closed||!status.queue.owner.as_ref().is_some_and(|o|o.model.target(fence).is_ok()){return Err(Failure::new("queue_stale",9));}
        status.queue.skipped=status.queue.skipped.saturating_add(1);
    }
    if *consecutive>=5 {return Err(Failure::new("track_unavailable",14));}
    let skipped=next.skip_unavailable(pending).map_err(|_|Failure::new("track_unavailable",14))?;
    retarget(state,next,context,skipped);
    Ok(skipped)
}
// The step's target changed (skip, supplied page): so does a recorded outage boundary, same track end.
fn retarget(state:&Shared,next:&model::Queue,context:&QueueContext,pending:model::Ticket) {
    let mut status=state.lock().unwrap_or_else(|e|e.into_inner());
    if let Some(boundary)=status.queue.boundary.as_mut() {boundary.next=advanced(next,context,pending);}
}
// A FetchNext step's page (provider, or the filtered Liked memory block) committed to the private model copy,
// before the target track is prepared: an outage during that preparation restores the resolved track.
async fn supply(state:&Shared,next:&mut model::Queue,context:&mut QueueContext,pending:model::Ticket,session:&librespot_core::Session,budget:&mut FetchBudget,cancel:&mut Cancellation)->Result<()> {
    let batch=context.next_mode(session,&next.recent(),next.view().repeat==model::Repeat::Context,budget,cancel).await?;
    next.provide(pending,batch.rows.iter().map(|r|r.uri.clone()).collect(),batch.more).map_err(|_|Failure::new("queue_context",9))?;
    if batch.radio && !batch.rows.is_empty() {next.radio();}
    retarget(state,next,context,pending);
    Ok(())
}
pub async fn run(ticket:model::Ticket,player:Option<&ResidentPlayer>,state:&Shared,cancel:&mut Cancellation)->Result<()> {
    let (mut next,mut context,session)={
        let state=state.lock().unwrap_or_else(|e|e.into_inner());
        let owner=state.queue.owner.as_ref().ok_or_else(||Failure::new("queue_stale",9))?;
        owner.model.target(ticket).map_err(|_|Failure::new("queue_stale",9))?;
        (owner.model.clone(),owner.context.clone(),state.active_session.clone().ok_or_else(||Failure::new("queue_stale",9))?)
    };
    let player=player.ok_or_else(||Failure::new("resident_playback",9))?;
    let select_started=std::time::Instant::now();
    if ticket.stop_required {player.stop(cancel).await?;}
    let stop_ms=select_started.elapsed().as_millis()as u64;
    let stopped=player.handle().snapshot()?;
    if stopped.failed||stopped.sink_running||stopped.control_pending||stopped.load_pending||stopped.phase!="stopped" {
        return Err(Failure::new("resident_playback",9));
    }
    let mut pending=ticket;
    let mut consecutive=0;
    let mut budget = FetchBudget::new();
    loop {
        if pending.target==model::Target::FetchNext {supply(state,&mut next,&mut context,pending,&session,&mut budget,cancel).await?;}
        let Some(uri)=next.target(pending).map_err(|_|Failure::new("queue_stale",9))?.map(str::to_owned) else {
            if consecutive>0 {return Err(Failure::new("track_unavailable",14));}
            next.terminal(pending).map_err(|_|Failure::new("queue_context",9))?;
            let mut state=state.lock().unwrap_or_else(|e|e.into_inner());
            let owner=state.queue.owner.as_mut().ok_or_else(||Failure::new("queue_stale",9))?;
            owner.model.target(ticket).map_err(|_|Failure::new("queue_stale",9))?;
            owner.model=next;owner.context=context;return Ok(());
        };
        let row=context.row(&uri).ok_or_else(||Failure::new("queue_context",9))?;
        {let status=state.lock().unwrap_or_else(|e|e.into_inner());
            if status.mutations_closed||!status.queue.owner.as_ref().is_some_and(|o|o.model.target(ticket).is_ok()){return Err(Failure::new("queue_stale",9));}
        }
        let lookup=async {
            let mut never:Cancellation=Box::pin(std::future::pending());
            catalog::collection::contains(&session,&uri,&mut never).await.ok()
        };
        let mut selection_cancel:Cancellation=Box::pin(std::future::pending());
        let selected=playback::select_with_lookup(player.select_at(&uri,&mut selection_cancel,select_started,stop_ms),lookup,cancel).await;
        let saved=match selected {
            Err(failure) if failure.phase=="track_unavailable" => {
                // select returns this only before enqueue_load: no Player state to recover,
                // no failure latch to clear, and no synthetic terminal evidence.
                pending=skip_unavailable(state,ticket,&mut next,pending,&mut consecutive,&context)?;
                context.retain(|uri| next.retained().any(|item| item == uri));
                continue;
            },
            Err(failure)=>return Err(failure),
            Ok(saved)=>saved,
        };
        let observed=player.handle().snapshot()?;
        if observed.failed||observed.phase!="playing"||!observed.sink_running||observed.pcm_samples==0||observed.control_pending {
            return Err(Failure::new("resident_playback",9));
        }
        next.started(pending,observed.generation).map_err(|_|Failure::new("queue_stale",9))?;
        context.retain(|uri| next.retained().any(|item| item == uri));
        return committed(&mut state.lock().unwrap_or_else(|e|e.into_inner()),ticket,next,context,row,saved,observed,stopped.generation);
    }
}
// A started queue step becomes the current track: it supersedes any earlier Select intent and boundary.
fn committed(state:&mut State,ticket:model::Ticket,next:model::Queue,context:QueueContext,row:catalog::CatalogRow,saved:Option<bool>,observed:PlaybackView,before:u64)->Result<()> {
    let owner=state.queue.owner.as_mut().ok_or_else(||Failure::new("queue_stale",9))?;
    owner.model.target(ticket).map_err(|_|Failure::new("queue_stale",9))?;
    owner.model=next;owner.context=context;owner.current=row.clone().into();owner.saved=saved;
    state.artwork.selected(row.art,before);
    state.queue.error=None;state.queue.boundary=None;state.queue.selected=false;state.playback=observed;
    if let Some(c)=&state.recovery_context {c.playback_started();}
    remember(state,row);
    Ok(())
}

pub fn finish(state:&Shared,result:&Result<Operation<()>>) {
    let mut state=state.lock().unwrap_or_else(|e|e.into_inner());state.load_queued=false;
    // Session loss can win while the helper starts, before the next Load.
    // Leave any natural step for the recovery monitor. Latching a local
    // output fault here would prevent a clean invalidated-player handoff.
    if let Err(failure) = result {
        // If the monitor went first, its local stop wins the outer
        // select_with_lookup race and reports resident_playback instead.
        let handoff = state.recovery_context.as_ref().is_some_and(|c| c.invalidating());
        if failure.kind == 1 && match failure.phase {
            "session_invalidated" => handoff || state.active_session.as_ref().is_some_and(|s| s.is_invalid()),
            "resident_playback" => handoff,
            _ => false,
        } {
            return;
        }
    }
    // Only a network-class failure (the outage itself) keeps the boundary for session recovery.
    let outage=matches!(result,Err(f) if super::epoch_recovery::restore_retryable(f)||(matches!(f.kind,4|14)&&f.phase!="track_unavailable"));
    if !outage {state.queue.boundary=None;}
    match result {
        Err(failure) if failure.phase=="track_unavailable"=>{state.queue.failed("track_unavailable");},
        Err(failure) if failure.phase.starts_with("queue_")||failure.phase.starts_with("library_")||failure.phase.starts_with("catalog_")=>{
            let radio=failure.phase=="queue_radio";
            state.queue.failed(if radio{"radio_unavailable"}else if failure.kind==8{"queue_limit"}else{"queue_unavailable"});
        },
        Err(_)=>{state.playback_failed();},
        Ok(Operation::Stopped|Operation::Logout)=>state.queue.disarm(),
        Ok(Operation::Complete(()))=>{},
    }
}

#[cfg(test)]
#[path="queue_actor_tests.rs"]
mod spotify_queue_tests;

// Session-only MRU: successful playback loads only, never admission or browsing.
pub fn remember(state: &mut State, row: catalog::CatalogRow) {
    state.recent.retain(|old| old.uri != row.uri);
    state.recent.insert(0, row);
    state.recent.truncate(32);
}
