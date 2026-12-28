//! Private bounded provider cursor; no serialization or account-content logging.
use super::*;
use librespot_protocol::{autoplay_context_request::AutoplayContextRequest,
    context::Context as ProtoContext,context_page::ContextPage as ProtoPage};
use std::{collections::VecDeque, sync::Arc, time::Duration};

#[derive(Clone)]
enum Source {FilteredLiked {rows:Arc<Vec<CatalogRow>>,next:usize,tail:paging::Pager},Library(Arc<library_browser::Browser>),Liked(paging::Pager),Radio(Arc<Radio>),End}
#[derive(Clone)]
pub struct QueueContext {
    source: Source,
    origin: Option<String>,
    // A window usually loses just one history row. Copy its references
    // on eviction, keeping the remaining titles, artists and URIs shared.
    cache: Arc<Vec<Arc<CatalogRow>>>,
}
pub struct Batch {pub rows:Vec<CatalogRow>,pub more:bool,pub radio:bool}
// Each browser window reads at most two raw playlist pages. Continue only
// across empty windows, sharing the same bound with a single repeat wrap.
const LIBRARY_WINDOWS: u8 = 4;

// Owned by one manual or natural transition, including any further fetches
// after an unavailable occurrence. Never persisted in a recovery snapshot.
pub struct FetchBudget {
    windows: u8,
    restarted: bool,
    deadline: Option<tokio::time::Instant>,
}

impl FetchBudget {
    pub fn new() -> Self {
        Self { windows: LIBRARY_WINDOWS, restarted: false, deadline: None }
    }
}

async fn next_library(
    session: &Session,
    start: &library_browser::Browser,
    repeat: bool,
    budget: &mut FetchBudget,
    cancel: &mut Cancellation,
) -> Result<Option<(library_browser::Browser, Vec<CatalogRow>)>> {
    use library_browser::Action;
    // A prior fetch after the wrap supplied at least one track. Reaching
    // the end again means preflight rejected it, even with a non-track tail.
    let wrapped_batch_supplied = budget.restarted;
    let mut page = None;
    loop {
        let current = page.as_ref().unwrap_or(start);
        let action = if current.has_more() {
            Action::Next
        } else if !repeat {
            return Ok(None);
        } else if budget.restarted {
            return Err(if wrapped_batch_supplied {
                fail("track_unavailable", 14)
            } else {
                fail("queue_empty_page", 9)
            });
        } else {
            budget.restarted = true;
            Action::Restart
        };
        budget.windows = budget.windows.checked_sub(1).ok_or_else(|| fail("queue_limit", 8))?;
        let next = library_browser::native(session, action, Some(current), cancel).await?;
        let rows = next.tracks();
        let (snapshot, _) = next.queue_snapshot()?;
        if !rows.is_empty() {
            return Ok(Some((snapshot, rows)));
        }
        page = Some(snapshot);
    }
}

fn row_cache(rows: Vec<CatalogRow>) -> Arc<Vec<Arc<CatalogRow>>> {
    Arc::new(rows.into_iter().map(Arc::new).collect())
}

impl QueueContext {
    pub fn library(browser:&library_browser::Browser,rows:Vec<CatalogRow>)->Result<Self> {
        let (snapshot,origin)=browser.queue_snapshot()?;
        Ok(Self{source:Source::Library(Arc::new(snapshot)),origin:Some(origin),cache:row_cache(rows)})
    }
    pub fn filtered_liked(rows:Arc<Vec<CatalogRow>>,tail:paging::Pager,position:usize)->Result<(Self,Vec<String>,usize)> {
        if position>=rows.len() {return Err(fail("queue_context",9));}
        let start=position/ROWS*ROWS;
        let cache=rows.iter().skip(start).take(ROWS).cloned().collect::<Vec<_>>();
        let items=cache.iter().map(|r|r.uri.clone()).collect();
        let next=start+cache.len();
        let source=if next==rows.len() {Source::Liked(tail)} else {Source::FilteredLiked{rows,next,tail}};
        Ok((Self{source,origin:None,cache:row_cache(cache)},items,position-start))
    }
    pub fn liked(pager:Option<&paging::Pager>,rows:Vec<CatalogRow>)->Self {
        Self{source:pager.map(|p|Source::Liked(p.queue_snapshot())).unwrap_or(Source::End),origin:None,cache:row_cache(rows)}
    }
    pub fn radio(seed:String,row:CatalogRow)->Result<Self> {
        if !valid_track(&seed){return Err(radio_fail());}
        Ok(Self{source:Source::Radio(Arc::new(Radio::new(seed))),origin:None,cache:row_cache(vec![row])})
    }
    pub fn row(&self,uri:&str)->Option<CatalogRow> {self.cache.iter().find(|r|r.uri==uri).map(|row| row.as_ref().clone())}
    pub fn retain(&mut self, keep: impl Fn(&str) -> bool) {
        if !self.cache.iter().all(|row| keep(&row.uri)) {
            Arc::make_mut(&mut self.cache).retain(|row| keep(&row.uri));
        }
    }
    pub fn more(&self)->bool {match &self.source {
        Source::FilteredLiked{rows,next,tail}=>*next<rows.len()||tail.queue_has_more(),Source::Library(_)|Source::Radio(_)=>true,Source::Liked(p)=>p.queue_has_more(),Source::End=>false,
    }}
    #[cfg(all(test, feature = "offline-native-catalog-test"))]
    pub async fn next(&mut self,session:&Session,recent:&[String],cancel:&mut Cancellation)->Result<Batch> {
        self.next_mode(session,recent,false,&mut FetchBudget::new(),cancel).await
    }
    pub async fn next_mode(&mut self,session:&Session,recent:&[String],repeat_context:bool,budget:&mut FetchBudget,cancel:&mut Cancellation)->Result<Batch> {
        // Sparse playlists may need several windows. All page reads, a repeat
        // wrap or radio fallback share one cancellation and 30-second deadline.
        let deadline = *budget.deadline.get_or_insert_with(|| tokio::time::Instant::now() + Duration::from_secs(30));
        let future=async {
            if tokio::time::Instant::now() >= deadline {
                return Err(fail("queue_provider", 4));
            }
            let mut rows=Vec::new();let mut radio=false;
            let mut restart_cancel:Cancellation=Box::pin(std::future::pending());
            match &self.source {
                Source::FilteredLiked{rows:all,next,tail}=>{
                    if *next<all.len() {
                        rows=all.iter().skip(*next).take(ROWS).cloned().collect();
                        let following=*next+rows.len();
                        // Release this queue's shared scan as soon as its final
                        // cached block is consumed (browser/cache may still own it).
                        self.source=if following==all.len() {Source::Liked(tail.clone())}
                            else {Source::FilteredLiked{rows:all.clone(),next:following,tail:tail.clone()}};
                    } else {
                        let pager=tail.clone();
                        self.source=Source::Liked(pager.clone());
                        if pager.queue_has_more() {
                            let next=pager.queue_next(session,&mut restart_cancel).await?;
                            rows=next.rows;self.source=Source::Liked(next.pager.queue_snapshot());
                        }
                    }
                },
                Source::Library(browser) => {
                    if let Some((next, tracks)) = next_library(session, browser, repeat_context, budget, &mut restart_cancel).await? {
                        rows = tracks;
                        self.source = Source::Library(Arc::new(next));
                    }
                },
                Source::Liked(pager) if pager.queue_has_more()=>{
                    let mut never:Cancellation=Box::pin(std::future::pending());
                    let next=pager.queue_next(session,&mut never).await?;
                    rows=next.rows;self.source=Source::Liked(next.pager.queue_snapshot());
                },
                _=>{},
            }
            if rows.is_empty() {
                if matches!(self.source, Source::Library(_)) {
                    let origin=self.origin.take().ok_or_else(||fail("queue_context",9))?;
                    self.source=Source::Radio(Arc::new(Radio::new(origin)));
                }
                if repeat_context && rows.is_empty() {
                    if let Source::FilteredLiked{tail,..}=&self.source {
                        let next=tail.queue_restart(session,&mut restart_cancel).await?;
                        rows=next.rows;self.source=Source::Liked(next.pager.queue_snapshot());
                    }
                    if rows.is_empty() {if let Source::Liked(pager)=&self.source {
                        let next=pager.queue_restart(session,&mut restart_cancel).await?;
                        rows=next.rows;self.source=Source::Liked(next.pager.queue_snapshot());
                    }}
                }
                if rows.is_empty() {match &mut self.source {
                    Source::Radio(cursor)=>{rows=Arc::make_mut(cursor).next(session,recent).await?;radio=true;},
                    Source::Liked(p) if p.queue_has_more()=>return Err(fail("queue_empty_page",9)),
                    _=>{},
                }}
            }
            let more=match &self.source {
                Source::FilteredLiked{rows,next,tail}=>*next<rows.len()||tail.queue_has_more(),
                Source::Library(_)=>true,Source::Liked(p)=>p.queue_has_more(),
                Source::Radio(cursor)=>!cursor.pages.is_empty(),Source::End=>false,
            };
            for row in &rows {if !self.cache.iter().any(|r|r.uri==row.uri){Arc::make_mut(&mut self.cache).push(Arc::new(row.clone()));}}
            // 32 history + current + one window; at most one additional staged window.
            if self.cache.len()>33+2*ROWS {return Err(fail("queue_limit",8));}
            Ok(Batch{rows,more,radio})
        };
        let result = tokio::select! { biased;
            _ = cancel.as_mut() => Err(fail("queue_provider", 1)),
            outcome = tokio::time::timeout_at(deadline, future) =>
                outcome.unwrap_or_else(|_| Err(fail("queue_provider", 4))),
        };
        match result {Err(error) if matches!(self.source,Source::Radio(_))=>Err(fail("queue_radio",error.kind)),other=>other}
    }
}

#[derive(Clone)]
struct RadioPage {tracks:VecDeque<String>,page:Option<String>,next:Option<String>}
#[derive(Clone)]
struct Radio {seed:String,started:bool,pages:VecDeque<RadioPage>,visited:VecDeque<String>}
fn radio_fail()->Failure {fail("queue_radio",9)}
fn page(raw:ProtoPage)->Result<RadioPage> {
    if raw.loading.unwrap_or(false)||raw.tracks.len()>256 {return Err(radio_fail());}
    let link=|s:Option<String>|->Result<Option<String>> {
        match s.filter(|s|!s.is_empty()){Some(s)=>{paging::link_endpoint(&s)?;Ok(Some(s))},None=>Ok(None)}
    };
    let mut tracks=VecDeque::new();
    for track in raw.tracks {
        let uri=track.uri.ok_or_else(radio_fail)?;
        if !uri.starts_with("spotify:track:") {continue;}
        if !valid_track(&uri){return Err(radio_fail());}
        if let Some(gid)=track.gid {
            let id=SpotifyId::from_base62(&uri[14..]).map_err(|_|radio_fail())?;
            if gid.len()!=16 || gid.as_slice()!=id.id.to_be_bytes(){return Err(radio_fail());}
        }
        tracks.push_back(uri);
    }
    Ok(RadioPage{tracks,page:link(raw.page_url)?,next:link(raw.next_page_url)?})
}
fn context(body:&[u8])->Result<VecDeque<RadioPage>> {
    if body.len()>MAX_BODY {return Err(radio_fail());}
    let text=std::str::from_utf8(body).map_err(|_|radio_fail())?;
    let shape:Value=serde_json::from_str(text).map_err(|_|radio_fail())?;
    if !shape.get("pages").is_some_and(Value::is_array) {return Err(radio_fail());}
    let raw:ProtoContext=protobuf_json_mapping::parse_from_str(text).map_err(|_|radio_fail())?;
    if raw.loading.unwrap_or(false)||raw.pages.len()>8 {return Err(radio_fail());}
    let mut result=VecDeque::new();let mut count=0;
    for value in raw.pages {let p=page(value)?;count+=p.tracks.len();if count>256{return Err(radio_fail());}result.push_back(p);}
    Ok(result)
}
fn continuation(body:&[u8])->Result<RadioPage> {
    if body.len()>MAX_BODY{return Err(radio_fail());}
    let text=std::str::from_utf8(body).map_err(|_|radio_fail())?;
    let shape:Value=serde_json::from_str(text).map_err(|_|radio_fail())?;
    if !(shape.get("tracks").is_some_and(Value::is_array)||shape.get("page_url").is_some()
        ||shape.get("pageUrl").is_some()||shape.get("next_page_url").is_some()||shape.get("nextPageUrl").is_some()) {return Err(radio_fail());}
    page(protobuf_json_mapping::parse_from_str(text).map_err(|_|radio_fail())?)
}
impl Radio {
    fn new(seed:String)->Self {Self{seed,started:false,pages:VecDeque::new(),visited:VecDeque::new()}}
    async fn fetch(session:&Session,target:&str,body:Option<Vec<u8>>,used:&mut u8)->Result<Bytes> {
        if *used>=3 || session.is_invalid(){return Err(radio_fail());}*used+=1;
        let operation=async {
            let raw=session.spclient().base_url().await.map_err(|_|radio_fail())?;
            let url=paging::page_url(&raw,target)?;
            let mut attempted=false;let mut status=0;
            let media=if body.is_some(){RequestMedia::ProtobufJson}else{RequestMedia::Json};
            request_media(session,url,body,media,"queue_radio",&mut attempted,&mut status).await
        };
        tokio::time::timeout(Duration::from_secs(10),operation).await.map_err(|_|radio_fail())?
    }
    async fn next(&mut self,session:&Session,recent:&[String])->Result<Vec<CatalogRow>> {
        let username=Zeroizing::new(session.username());let mut used=0;
        let first=!self.started;
        if first {
            if recent.len()>32||recent.iter().any(|u|!valid_track(u)) {return Err(radio_fail());}
            let request=AutoplayContextRequest{context_uri:Some(self.seed.clone()),recent_track_uri:recent.to_vec(),..Default::default()};
            let body=request.write_to_bytes().map_err(|_|radio_fail())?;
            if body.len()>4096 {return Err(radio_fail());}
            self.pages=context(&Self::fetch(session,"/context-resolve/v1/autoplay",Some(body),&mut used).await?)?;self.started=true;
        }
        let mut uris=Vec::new();
        while uris.len()<ROWS {
            let Some(front)=self.pages.front_mut() else{break;};
            if let Some(uri)=front.tracks.pop_front(){front.page=None;uris.push(uri);continue;}
            let link=front.page.take().or_else(||front.next.take());
            if let Some(link)=link {
                if self.visited.iter().any(|v|v==&link){return Err(radio_fail());}
                if self.visited.len()==32 {self.visited.pop_front();}self.visited.push_back(link.clone());
                let next=continuation(&Self::fetch(session,&link,None,&mut used).await?)?;
                self.pages.pop_front();self.pages.push_front(next);
            } else {self.pages.pop_front();}
        }
        if session.is_invalid()||session.username()!=username.as_str(){return Err(radio_fail());}
        if uris.is_empty(){return if first {Err(radio_fail())}else{Ok(Vec::new())};}
        // Hydrate unique identities once, then reconstruct every occurrence.
        let mut unique=Vec::new();for uri in &uris{if !unique.contains(uri){unique.push(uri.clone());}}
        let rows=tokio::time::timeout(Duration::from_secs(10),metadata_request(session,&unique,&mut Stats::default()))
            .await.map_err(|_|radio_fail())?.map_err(|_|radio_fail())?;
        if session.is_invalid()||session.username()!=username.as_str(){return Err(radio_fail());}
        uris.iter().map(|uri|rows.iter().find(|r|r.uri==*uri).cloned().ok_or_else(radio_fail)).collect()
    }
}

#[cfg(test)]
#[path="queue_provider_tests.rs"]
mod spotify_queue_tests;
