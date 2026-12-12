//! Private opaque forward-page walker. Deep Previous replays a mutable root;
//! it does not claim that the provider exposes a revision or previous cursor.
use super::*;
use std::{collections::VecDeque, sync::Arc};

pub const HISTORY: usize = 8;
const MAX_LINK: usize = 2048;
const PHASE: &str = "catalog_paging";
const WINDOW_REQUESTS: u16 = 64;
// 2,000 tracks even at 12 per page, 20 metadata batches and a lookahead.
// A stream of fresh empty links must also finish within this budget.
const FILTER_REQUESTS: u16 = 192;

#[derive(Clone, PartialEq, Eq)]
pub enum Root {
    Search(String),
    Collection,
}
impl Root {
    fn context(&self, account: &str) -> Result<String> {
        match self {
            Self::Search(query) if !query.trim().is_empty() && query.len() <= 96
                && !query.chars().any(char::is_control) =>
                Ok(format!("spotify:search:{}", component(query))),
            Self::Collection if account::valid_native_username(account) =>
                Ok(format!("spotify:user:{}:collection", component(account))),
            _ => Err(fail(PHASE, 3)),
        }
    }
}

// No Debug/Serialize implementations: account names, cursor URLs and query
// contents are never fixture diagnostics or public control handles.
#[derive(Clone)]
pub struct Binding {
    pub instance: String,
    pub generation: u64,
    account: Zeroizing<String>,
}
impl Binding {
    pub fn native(session: &Session, instance: String, generation: u64) -> Result<Self> {
        if session.is_invalid() { return Err(fail("session_invalidated", 1)); }
        let account = Zeroizing::new(session.username());
        if !account::valid_native_username(&account) { return Err(fail(PHASE, 9)); }
        Ok(Self { instance, generation, account })
    }
    fn same_epoch(&self, other: &Self) -> bool {
        self.instance == other.instance && self.account.as_str() == other.account.as_str()
    }
}

// Snapshot only validated root geometry; never serialize links or catalog text.
#[derive(Clone, Copy, serde::Serialize)]
pub struct RootGeometry {
    pub eligible_inline_tracks: u32,
    pub root_page_count: u32,
    pub last_page_next_link: bool,
    pub unresolved_page_hydration: bool,
}
impl RootGeometry {
    fn capture(pages: &VecDeque<Page>) -> Self {
        Self {
            eligible_inline_tracks: pages.iter().flat_map(|page| &page.tracks)
                .filter(|track| track.uri.as_deref().is_some_and(|uri| uri.starts_with("spotify:track:"))).count() as u32,
            root_page_count: pages.len() as u32,
            last_page_next_link: pages.back().is_some_and(|page| page.next_page_url.is_some()),
            unresolved_page_hydration: pages.iter().any(|page| page.tracks.is_empty() && page.page_url.is_some()),
        }
    }
}

pub struct Window {
    pub rows: Vec<CatalogRow>,
    pub offset: u32,
    pub has_more: bool,
    // This operation validated a native next-link body, including lookahead.
    pub native_next_link_body_validated: bool,
    pub pager: Pager,
}

#[derive(Clone, Default)]
struct Cycle {
    anchor: Option<String>,
    distance: u64,
    power: u64,
}
impl Cycle {
    // Brent's repeated-link detector retains one bounded token, not a growing
    // URL set. It detects deterministic forward cursor cycles after finite work.
    fn visit(&mut self, token: &str) -> Result<()> {
        if self.anchor.as_deref() == Some(token) { return Err(fail("catalog_page_cycle", 9)); }
        if self.anchor.is_none() {
            self.anchor = Some(token.into()); self.power = 1; self.distance = 0;
        } else {
            self.distance = self.distance.checked_add(1).ok_or_else(|| fail(PHASE, 8))?;
            if self.distance == self.power {
                self.anchor = Some(token.into());
                self.power = self.power.checked_mul(2).ok_or_else(|| fail(PHASE, 8))?;
                self.distance = 0;
            }
        }
        Ok(())
    }
}

#[derive(Clone)]
struct Cursor {
    // Pages are immutable once validated. Navigation and queue copies own their
    // position independently, even when a page spans several windows.
    pages: VecDeque<Arc<Page>>,
    index: usize,
    peek: Option<String>,
    cycle: Cycle,
    // Cross-response duplicate protection is bounded. It is not an assertion
    // that an arbitrary mutable catalog is globally duplicate-free.
    recent: VecDeque<[u8; 22]>,
}
#[derive(Clone)]
struct Checkpoint { offset: u32, cursor: Arc<Cursor> }
#[derive(Clone)]
pub struct Pager {
    geometry: Option<RootGeometry>,
    root: Root,
    binding: Binding,
    offset: u32,
    next: Arc<Cursor>,
    has_more: bool,
    history: VecDeque<Checkpoint>,
}
impl Pager {
    pub fn rebind(&mut self, instance:&str, generation:u64) {self.binding.instance=instance.to_owned();self.binding.generation=generation;}
    pub fn queue_snapshot(&self) -> Self {
        Self {
            geometry: self.geometry,
            root: self.root.clone(),
            binding: self.binding.clone(),
            offset: self.offset,
            next: self.next.clone(),
            has_more: self.has_more,
            history: VecDeque::new(),
        }
    }
    pub fn queue_has_more(&self)->bool {self.has_more}
    #[cfg(test)]
    /// Host tests: a finished Liked tail (no further provider page).
    pub fn terminal_fixture()->Self {
        Pager{geometry:None,root:Root::Collection,binding:Binding{instance:String::new(),generation:0,account:Zeroizing::new(String::new())},
            offset:0,next:Arc::new(Cursor::new(VecDeque::new())),has_more:false,history:VecDeque::new()}
    }
    pub async fn queue_restart(&self,session:&Session,cancel:&mut Cancellation)->Result<Window> {
        if self.root!=Root::Collection{return Err(fail(PHASE,9));}
        native(session,self.root.clone(),self.binding.instance.clone(),
            self.binding.generation.checked_add(1).ok_or_else(||fail(PHASE,8))?,None,None,0,cancel).await
    }
    pub async fn queue_next(&self,session:&Session,cancel:&mut Cancellation)->Result<Window> {
        if self.root!=Root::Collection{return Err(fail(PHASE,9));}
        let generation=self.binding.generation.checked_add(1).ok_or_else(||fail(PHASE,8))?;
        let offset=self.offset.checked_add(ROWS as u32).ok_or_else(||fail(PHASE,8))?;
        let binding=Binding::native(session,self.binding.instance.clone(),generation)?;
        window(&mut Source::NativeQueue(session,4),self.root.clone(),binding,Some(self),Some(self.binding.generation),offset,cancel).await
    }

    pub fn root_geometry(&self) -> Option<RootGeometry> { self.geometry }
    pub fn matches(&self, root: &Root, binding: &Binding, previous: u64) -> bool {
        self.root == *root && self.binding.same_epoch(binding) && self.binding.generation == previous
    }
    #[cfg(any(test, feature = "qualification"))]
    pub fn retained_checkpoints(&self) -> usize { self.history.len() }
}

pub(super) fn link_endpoint(raw: &str) -> Result<String> {
    if raw.is_empty() || raw.len() > MAX_LINK || !raw.is_ascii()
        || raw.bytes().any(|b| b <= 0x20 || b == 0x7f)
        || raw.contains(['#', '\\']) { return Err(fail("catalog_page_target", 9)); }
    let endpoint = if let Some(rest) = raw.strip_prefix("hm://") {
        // The hm authority is a Spotify service namespace, never an Internet
        // authority. It becomes the first path segment on the approved AP.
        let (namespace, _) = rest.split_once('/').ok_or_else(|| fail("catalog_page_target", 9))?;
        if namespace.is_empty() || !namespace.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b,b'-'|b'_')) {
            return Err(fail("catalog_page_target", 9));
        }
        format!("/{rest}")
    } else if raw.starts_with('/') && !raw.starts_with("//") { raw.into() }
    else { return Err(fail("catalog_page_target", 9)); };
    let path = endpoint.split('?').next().unwrap();
    for segment in path.split('/') {
        let mut decoded = Vec::new(); let bytes = segment.as_bytes(); let mut i=0;
        while i<bytes.len() {
            let b = if bytes[i]==b'%' {
                if i+2>=bytes.len() { return Err(fail("catalog_page_target",9)); }
                let hex=|v:u8| (v as char).to_digit(16).map(|n|n as u8);
                let hi=hex(bytes[i+1]).ok_or_else(||fail("catalog_page_target",9))?;
                let lo=hex(bytes[i+2]).ok_or_else(||fail("catalog_page_target",9))?;
                i+=3; (hi<<4)|lo
            } else {let b=bytes[i];i+=1;b};
            if b<=0x20 || b==0x7f || matches!(b,b'/'|b'\\'|b'#'|b'%') {
                return Err(fail("catalog_page_target",9));
            }
            decoded.push(b);
        }
        if decoded==b"." || decoded==b".." { return Err(fail("catalog_page_target",9)); }
    }
    Ok(endpoint)
}
pub(super) fn page_url(raw_base: &str, endpoint: &str) -> Result<Url> {
    let endpoint = link_endpoint(endpoint)?;
    let approved = base(raw_base, PHASE)?;
    let url = Url::parse(&format!("{}{}", approved.as_str().trim_end_matches('/'), endpoint))
        .map_err(|_|fail("catalog_page_target",9))?;
    if url.origin()!=approved.origin() || url.fragment().is_some()
        || url.path()!=endpoint.split('?').next().unwrap() {
        return Err(fail("catalog_page_target",9));
    }
    Ok(url)
}
fn validate_pages(pages: &mut [Page]) -> Result<()> {
    if pages.len()>MAX_PAGES {return Err(fail("catalog_page_limit",8));}
    let mut count=0usize;let mut seen=HashSet::new();
    for page in pages {
        if page.loading==Some(true) {return Err(fail("catalog_page_loading",9));}
        for target in [&mut page.page_url,&mut page.next_page_url] {
            if target.as_deref()==Some("") {*target=None;}
            if let Some(raw)=target { *raw=link_endpoint(raw)?; }
        }
        count=count.checked_add(page.tracks.len()).ok_or_else(||fail("catalog_page_limit",8))?;
        if count>MAX_TRACKS {return Err(fail("catalog_page_limit",8));}
        for track in &page.tracks {
            let uri=track.uri.as_deref().ok_or_else(||fail(PHASE,3))?;
            if uri.starts_with("spotify:track:") {
                let id=identity(uri,PHASE)?;
                if let Some(raw)=&track.gid {if gid(raw,PHASE)?!=id.to_raw(){return Err(fail("catalog_page_identity",9));}}
                if !seen.insert(uri.to_owned()){return Err(fail("catalog_page_duplicate",9));}
            } else if uri.len()>256 || !uri.starts_with("spotify:") || uri.chars().any(char::is_control) {
                return Err(fail(PHASE,3));
            }
        }
    }
    Ok(())
}
fn root_pages(body: &[u8], expected: &str) -> Result<VecDeque<Page>> {
    if body.len()>MAX_BODY {return Err(fail("catalog_page_limit",8));}
    // A missing field must not turn an unrelated JSON object into an empty
    // successful catalog. Serde's default Vec alone cannot provide that proof.
    let value:Value=serde_json::from_slice(body).map_err(|_|fail(PHASE,3))?;
    if !value.get("pages").and_then(Value::as_array).is_some_and(|pages|pages.iter().all(page_payload_present)) {
        return Err(fail("catalog_page_shape",3));
    }
    let mut context:Context=serde_json::from_value(value).map_err(|_|fail(PHASE,3))?;
    if context.uri.as_deref()!=Some(expected){return Err(fail("catalog_context_identity",9));}
    if context.loading==Some(true){return Err(fail("catalog_page_loading",9));}
    validate_pages(&mut context.pages)?;
    Ok(context.pages.into())
}
fn page_payload_present(value:&Value)->bool {
    value.get("tracks").is_some_and(Value::is_array)
        || value.get("page_url").or_else(||value.get("pageUrl")).and_then(Value::as_str)
            .is_some_and(|target|!target.is_empty()&&link_endpoint(target).is_ok())
}
fn continuation_page(body: &[u8]) -> Result<Page> {
    if body.len()>MAX_BODY {return Err(fail("catalog_page_limit",8));}
    let value:Value=serde_json::from_slice(body).map_err(|_|fail(PHASE,3))?;
    let object=value.as_object().ok_or_else(||fail(PHASE,3))?;
    if object.contains_key("uri") || object.contains_key("pages")
        || !page_payload_present(&value) {
        return Err(fail("catalog_page_shape",3));
    }
    let mut page:Page=serde_json::from_value(value).map_err(|_|fail(PHASE,3))?;
    validate_pages(std::slice::from_mut(&mut page))?;
    // Explicit empty tracks with a next link is an unresolved nonterminal
    // continuation. Cursor follows it; only exhaustion of all links is terminal.
    Ok(page)
}

enum Source<'a> {
    Native(&'a Session,u16),
    NativeQueue(&'a Session,u16),
    #[cfg(any(test, feature = "qualification"))]
    Generated(&'a mut Generated,u16),
}
impl Source<'_> {
    fn queue_budget(&mut self)->Result<()> {
        let phase=if matches!(self,Self::NativeQueue(..)) {"queue_limit"} else {"catalog_page_limit"};
        let remaining = match self {
            Self::Native(_, n) | Self::NativeQueue(_, n) => n,
            #[cfg(any(test, feature = "qualification"))]
            Self::Generated(_, n) => n,
        };
        if *remaining==0 {return Err(fail(phase,8));}
        *remaining-=1;Ok(())
    }

    fn check(&self, binding:&Binding)->Result<()> {
        let session = match self {
            Self::Native(session,_) | Self::NativeQueue(session,_) => session,
            #[cfg(any(test, feature = "qualification"))]
            Self::Generated(..) => return Ok(()),
        };
        if session.is_invalid(){return Err(fail("session_invalidated",1));}
        if session.username()!=binding.account.as_str(){return Err(fail("catalog_page_account",9));}
        Ok(())
    }
    async fn fetch(&mut self, root:bool, target:&str, binding:&Binding, cancel:&mut Cancellation)->Result<Bytes> {
        self.check(binding)?;self.queue_budget()?;
        let result=match self {
            Self::Native(session,_)|Self::NativeQueue(session,_)=>{
                let mut attempted=false;let mut status=0;
                let future=async {
                    let raw=session.spclient().base_url().await.map_err(|e|Failure::core(PHASE,e))?;
                    let url=if root {context_url(&raw,target,PHASE)?}else{page_url(&raw,target)?};
                    request(session,url,None,PHASE,&mut attempted,&mut status).await
                };
                bounded(PHASE,10,future,cancel).await
            },
            #[cfg(any(test, feature = "qualification"))]
            Self::Generated(generated,_)=>{
                bounded(PHASE,10,generated.fetch(root,target),cancel).await
            },
        }?;
        // Yield even after a ready/generated response so a long replay cannot
        // monopolize the actor's current-thread runtime and control lane.
        tokio::task::yield_now().await;
        self.check(binding)?;Ok(result)
    }
    async fn hydrate(&mut self, uris:&[String], binding:&Binding,cancel:&mut Cancellation)->Result<Vec<CatalogRow>> {
        self.check(binding)?;
        if uris.is_empty(){return Ok(Vec::new());}
        self.queue_budget()?;
        let mut stats=Stats::default();
        let rows=match self {
            Self::Native(session,_)|Self::NativeQueue(session,_)=>bounded("catalog_metadata",10,metadata_request(session,uris,&mut stats),cancel).await?,
            #[cfg(any(test, feature = "qualification"))]
            Self::Generated(_,_)=>{
                // Generated protobuf metadata follows the same identity-checked
                // hydrator. No fixture row bypass or real-account fallback.
                let body=generated_metadata(uris)?;
                hydrate(&body,uris,&mut stats)?
            },
        };
        self.check(binding)?;Ok(rows)
    }
}
impl Cursor {
    fn new(pages: VecDeque<Page>) -> Self {
        Self {
            pages: pages.into_iter().map(Arc::new).collect(),
            index: 0,
            peek: None,
            cycle: Cycle::default(),
            recent: VecDeque::new(),
        }
    }
    async fn take(&mut self, source:&mut Source<'_>,binding:&Binding,native_next_link_body_validated:&mut bool,cancel:&mut Cancellation)->Result<Option<String>> {
        if let Some(uri)=self.peek.take(){return Ok(Some(uri));}
        loop {
            source.check(binding)?;
            let Some(page)=self.pages.front() else{return Ok(None);};
            if let Some(track)=page.tracks.get(self.index) {
                self.index+=1;
                let uri=track.uri.as_ref().ok_or_else(||fail(PHASE,3))?;
                // validate_pages already checked the canonical base62 identity.
                let Some(id) = uri.strip_prefix("spotify:track:") else { continue };
                let id: [u8; 22] = id.as_bytes().try_into().map_err(|_| fail(PHASE, 3))?;
                if self.recent.contains(&id) { return Err(fail("catalog_page_duplicate", 9)); }
                if self.recent.len() == MAX_TRACKS { self.recent.pop_front(); }
                self.recent.push_back(id);
                return Ok(Some(uri.clone()));
            }
            // page_url is the current page body, not another page. Loaded
            // inline rows never cause an extra page_url request.
            if page.tracks.is_empty() {
                if let Some(target)=&page.page_url {
                    let fallback=page.next_page_url.clone();
                    self.cycle.visit(target)?;
                    let body=source.fetch(false,target,binding,cancel).await?;
                    let mut fetched=continuation_page(&body)?;
                    if fetched.next_page_url.is_none(){fetched.next_page_url=fallback;}
                    self.pages.pop_front();self.pages.push_front(Arc::new(fetched));self.index=0;continue;
                }
            }
            let finished=self.pages.pop_front().unwrap();self.index=0;
            if !self.pages.is_empty(){continue;}
            if let Some(target)=&finished.next_page_url {
                self.cycle.visit(target)?;
                let body=source.fetch(false,target,binding,cancel).await?;
                let fetched=continuation_page(&body)?;
                if matches!(&*source,Source::Native(_,_)|Source::NativeQueue(_,_)){*native_next_link_body_validated=true;}
                self.pages.push_back(Arc::new(fetched));continue;
            }
            return Ok(None);
        }
    }
    async fn more(&mut self,source:&mut Source<'_>,binding:&Binding,native_next_link_body_validated:&mut bool,cancel:&mut Cancellation)->Result<bool> {
        if self.peek.is_none(){self.peek=self.take(source,binding,native_next_link_body_validated,cancel).await?;}
        Ok(self.peek.is_some())
    }
}

async fn window(source:&mut Source<'_>,root:Root,binding:Binding,previous:Option<&Pager>,
    previous_generation:Option<u64>,offset:u32,cancel:&mut Cancellation)->Result<Window> {
    tokio::time::timeout(Duration::from_secs(30),
        window_inner(source,root,binding,previous,previous_generation,offset,cancel)).await
        .map_err(|_|fail(PHASE,4))?
}
async fn window_inner(source:&mut Source<'_>,root:Root,binding:Binding,previous:Option<&Pager>,
    previous_generation:Option<u64>,offset:u32,cancel:&mut Cancellation)->Result<Window> {
    // Never retain the witness in a cursor, checkpoint, or pager.
    let mut native_next_link_body_validated=false;
    if offset%ROWS as u32!=0{return Err(fail(PHASE,3));}
    let mut pager=if let Some(old)=previous {
        if !old.matches(&root,&binding,previous_generation.ok_or_else(||fail(PHASE,9))?)
            || !(old.offset.checked_add(ROWS as u32)==Some(offset)
                || old.offset.checked_sub(ROWS as u32)==Some(offset)) {
            return Err(fail("catalog_page_stale",9));
        }
        if offset>old.offset && !old.has_more{return Err(fail("catalog_page_terminal",9));}
        old.clone()
    }else{
        if offset!=0 || previous_generation.is_some(){return Err(fail("catalog_page_stale",9));}
        let context=root.context(&binding.account)?;
        let body=source.fetch(true,&context,&binding,cancel).await?;
        let pages=root_pages(&body,&context)?;
        let geometry=matches!(&*source,Source::Native(_,_)|Source::NativeQueue(_,_)).then(||RootGeometry::capture(&pages));
        Pager {geometry,root:root.clone(),binding:binding.clone(),offset:0,next:Arc::new(Cursor::new(pages)),has_more:false,history:VecDeque::new()}
    };
    let start=if previous.is_none() || offset>pager.offset {pager.next.clone()}
    else if let Some(saved)=pager.history.iter().find(|saved|saved.offset==offset) {saved.cursor.clone()}
    else {
        // No provider previous cursor is specified. Replay from the root with
        // bounded live state. A mutable root may now yield a different window.
        let context=root.context(&binding.account)?;
        let body=source.fetch(true,&context,&binding,cancel).await?;
        let pages=root_pages(&body,&context)?;
        pager.geometry=matches!(&*source,Source::Native(_,_)|Source::NativeQueue(_,_)).then(||RootGeometry::capture(&pages));
        let mut cursor=Cursor::new(pages);
        pager.history.clear();
        for skipped in 0..offset {
            if skipped % ROWS as u32 == 0 {
                if pager.history.len()==HISTORY {pager.history.pop_front();}
                pager.history.push_back(Checkpoint {offset:skipped,cursor:Arc::new(cursor.clone())});
            }
            if cursor.take(source,&binding,&mut native_next_link_body_validated,cancel).await?.is_none(){return Err(fail("catalog_page_replay_changed",9));}
            if skipped%32==0 {tokio::task::yield_now().await;}
        }
        Arc::new(cursor)
    };
    let mut cursor = (*start).clone();
    let mut uris = Vec::with_capacity(ROWS);
    for _ in 0..ROWS {match cursor.take(source,&binding,&mut native_next_link_body_validated,cancel).await?{Some(uri)=>uris.push(uri),None=>break}}
    // A navigation handle was issued for a real adjacent window. If mutable
    // replay now ends exactly at its start, do not turn disappearance into a
    // qualified empty terminal page. Empty initial Search remains legitimate.
    if offset>0 && uris.is_empty(){return Err(fail("catalog_page_replay_changed",9));}
    let has_more=cursor.more(source,&binding,&mut native_next_link_body_validated,cancel).await?;
    if has_more && uris.len()!=ROWS{return Err(fail(PHASE,9));}
    let rows=source.hydrate(&uris,&binding,cancel).await?;
    source.check(&binding)?;
    pager.history.retain(|saved|saved.offset!=offset);
    if pager.history.len()==HISTORY{pager.history.pop_front();}
    pager.history.push_back(Checkpoint {offset,cursor:start});
    pager.offset=offset;pager.next=Arc::new(cursor);pager.has_more=has_more;pager.binding=binding;
    Ok(Window {rows,offset,has_more,native_next_link_body_validated,pager})
}

pub async fn native(session:&Session,root:Root,instance:String,generation:u64,
    previous:Option<&Pager>,previous_generation:Option<u64>,offset:u32,cancel:&mut Cancellation)->Result<Window> {
    let binding=Binding::native(session,instance,generation)?;
    window(&mut Source::Native(session,WINDOW_REQUESTS),root,binding,previous,previous_generation,offset,cancel).await
}

// Scan-only batching: the public browser and queue still consume 20 rows.
// The protobuf endpoint accepts repeated EntityRequest; cap our batch at 100,
// retaining bounded response bytes and the existing per-entity validation.
pub(super) async fn filter_liked_scan(session: &Session, cancel: &mut Cancellation)
    -> Result<(Vec<CatalogRow>, Pager, Pager)> {
    let binding = Binding::native(session, "0".repeat(32), 1)?;
    let root = Root::Collection;
    let mut source = Source::Native(session, FILTER_REQUESTS);
    let context = root.context(&binding.account)?;
    let body = source.fetch(true, &context, &binding, cancel).await?;
    let pages = root_pages(&body, &context)?;
    let geometry = Some(RootGeometry::capture(&pages));
    let mut cursor = Cursor::new(pages);
    let mut rows = Vec::new();
    let mut parent = None;
    let mut witness = false;
    let mut more;
    loop {
        let mut uris = Vec::with_capacity(100);
        for _ in 0..100 {
            let Some(uri) = cursor.take(&mut source, &binding, &mut witness, cancel).await? else { break };
            uris.push(uri);
            if rows.len() + uris.len() == ROWS {
                let has_more = cursor.more(&mut source, &binding, &mut witness, cancel).await?;
                parent = Some(Pager { geometry, root: root.clone(), binding: binding.clone(), offset: 0,
                    next: Arc::new(cursor.clone()), has_more, history: VecDeque::new() });
            }
        }
        more = cursor.more(&mut source, &binding, &mut witness, cancel).await?;
        rows.extend(source.hydrate(&uris, &binding, cancel).await?);
        if rows.len() == 2000 || !more { break }
    }
    source.check(&binding)?;
    let tail = Pager { geometry, root, binding, offset: rows.len().saturating_sub(ROWS) as u32,
        next: Arc::new(cursor), has_more: more, history: VecDeque::new() };
    Ok((rows, parent.unwrap_or_else(|| tail.clone()), tail))
}

// The generated source is only constructed by the explicitly host-guarded
// fixture CLI. It supplies protobuf JSON, never arbitrary IPC URLs or tokens.
#[cfg(any(test, feature = "qualification"))]
pub struct Generated {
    pub requests:u32,
    pub root_requests:u32,
    pub delay:Duration,
    pub cycle:bool,
    pub empty:bool,
    pub total:u32,
}
use std::time::Duration;
#[cfg(any(test, feature = "qualification"))]
impl Default for Generated {
    fn default()->Self{Self{requests:0,root_requests:0,delay:Duration::ZERO,cycle:false,empty:false,total:360}}
}
#[cfg(any(test, feature = "qualification"))]
impl Generated {
    async fn fetch(&mut self,root:bool,target:&str)->Result<Bytes> {
        self.requests=self.requests.checked_add(1).ok_or_else(||fail(PHASE,8))?;
        if root {self.root_requests=self.root_requests.checked_add(1).ok_or_else(||fail(PHASE,8))?;}
        if !self.delay.is_zero(){tokio::time::sleep(self.delay).await;}
        generated_page(root,target,self.cycle,self.empty,self.total).map(Bytes::from)
    }
}
#[cfg(any(test, feature = "qualification"))]
pub async fn generated(source:&mut Generated,root:Root,instance:String,generation:u64,
    previous:Option<&Pager>,previous_generation:Option<u64>,offset:u32,cancel:&mut Cancellation)->Result<Window> {
    crate::host_only(true)?;
    let binding=Binding{instance,generation,account:Zeroizing::new("disc-fixture".into())};
    window(&mut Source::Generated(source,WINDOW_REQUESTS),root,binding,previous,previous_generation,offset,cancel).await
}

#[cfg(any(test, feature = "qualification"))]
fn generated_page(root:bool,target:&str,cycle:bool,empty:bool,total:u32)->Result<Vec<u8>> {
    use librespot_protocol::{context::Context as ProtoContext,context_page::ContextPage,context_track::ContextTrack as ProtoTrack};
    let mut page=ContextPage::new();
    if !root && matches!(target,"/fixture/empty"|"/fixture/terminal") {
        if target=="/fixture/empty" {
            page.set_next_page_url(if cycle {"hm://fixture/empty".into()}else{"hm://fixture/page/0".into()});
        }
        let serialized=protobuf_json_mapping::print_to_string(&page).map_err(|_|fail(PHASE,3))?;
        let mut value:Value=serde_json::from_str(&serialized).map_err(|_|fail(PHASE,3))?;
        value["tracks"]=json!([]);
        return serde_json::to_vec(&value).map_err(|_|fail(PHASE,3));
    }
    let start=if root {0}else{target.strip_prefix("/fixture/page/").ok_or_else(||fail(PHASE,9))?.parse::<u32>().map_err(|_|fail(PHASE,3))?};
    let total=if empty{0}else{total};
    for index in start..(start+12).min(total) {
        let id=SpotifyId{id:u128::from(index+1)};let mut track=ProtoTrack::new();
        track.set_uri(format!("spotify:track:{}",id.to_base62().map_err(|_|fail(PHASE,3))?));
        track.set_gid(id.to_raw().to_vec());page.tracks.push(track);
    }
    if cycle {page.set_next_page_url("hm://fixture/page/0".into());}
    else if start+12<total {page.set_next_page_url(format!("hm://fixture/page/{}",start+12));}
    if root {
        let mut context=ProtoContext::new();context.set_uri(target.into());
        if total>0{context.pages.push(page);}
        let serialized=protobuf_json_mapping::print_to_string(&context).map_err(|_|fail(PHASE,3))?;
        // Protobuf JSON permits omission of default fields. Make the generated
        // empty root's pages array explicit for the adapter's shape guard.
        if total==0 {
            let mut value:Value=serde_json::from_str(&serialized).map_err(|_|fail(PHASE,3))?;
            value["pages"]=json!([]);serde_json::to_vec(&value).map_err(|_|fail(PHASE,3))
        }else{Ok(serialized.into_bytes())}
    } else {protobuf_json_mapping::print_to_string(&page).map(|s|s.into_bytes()).map_err(|_|fail(PHASE,3))}
}
#[cfg(any(test, feature = "qualification"))]
fn generated_metadata(uris:&[String])->Result<Vec<u8>> {
    use librespot_protocol::{entity_extension_data::{EntityExtensionData,EntityExtensionDataHeader},
        extended_metadata::{EntityExtensionDataArray,EntityExtensionDataArrayHeader},metadata::Artist};
    let mut response=BatchedExtensionResponse::new();let mut array=EntityExtensionDataArray::new();
    array.extension_kind=EnumOrUnknown::new(ExtensionKind::TRACK_V4);
    let mut header=EntityExtensionDataArrayHeader::new();header.provider_error_status=200;array.header=protobuf::MessageField::some(header);
    for uri in uris {
        let mut track=Track::new();track.set_gid(identity(uri,PHASE)?.to_raw().to_vec());track.set_name("Synthetic paging track".into());
        let mut artist=Artist::new();artist.set_name("Synthetic artist".into());track.artist.push(artist);
        let mut entry=EntityExtensionData::new();entry.entity_uri=uri.clone();
        let mut header=EntityExtensionDataHeader::new();header.status_code=200;entry.header=protobuf::MessageField::some(header);
        let mut any=protobuf::well_known_types::any::Any::new();
        any.type_url=format!("type.googleapis.com/{}",Track::descriptor().full_name());
        any.value=track.write_to_bytes().map_err(|_|fail(PHASE,3))?;
        entry.extension_data=protobuf::MessageField::some(any);array.extension_data.push(entry);
    }
    response.extended_metadata.push(array);response.write_to_bytes().map_err(|_|fail(PHASE,3))
}

#[cfg(any(test, feature = "qualification"))]
pub async fn fixture_checks()->Result<u32> {
    crate::host_only(true)?;let mut checks=0u32;
    let mut check=|value:bool|->Result<()>{if !value{return Err(fail("catalog_paging_fixture",9));}checks=checks.checked_add(1).ok_or_else(||fail(PHASE,8))?;Ok(())};
    for bad in ["https://evil.invalid/a","//evil.invalid/a","hm://evil.invalid/a","hm://safe/../a","/safe/%2e%2e/a","/safe/%252e/a","/a#b","/a\n","/a\\b","hm://user@safe/a"] {check(link_endpoint(bad).is_err())?;}
    check(link_endpoint("hm://collection-web/v1/page?cursor=a%2Fb")?=="/collection-web/v1/page?cursor=a%2Fb")?;
    check(page_url("https://spclient.wg.spotify.com","//evil.invalid/a").is_err())?;
    check(continuation_page(br#"{}"#).is_err())?;
    for invalid in [br#"{"pageUrl":null}"#.as_slice(),br#"{"pageUrl":""}"#.as_slice(),
        br#"{"page_url":null}"#.as_slice(),br#"{"page_url":""}"#.as_slice()] {
        check(continuation_page(invalid).is_err())?;
    }
    check(continuation_page(br#"{"tracks":[],"loading":true}"#).is_err())?;
    check(continuation_page(br#"{"uri":"spotify:search:a","tracks":[]}"#).is_err())?;
    check(root_pages(br#"{"uri":"spotify:search:a"}"#,"spotify:search:a").is_err())?;
    check(root_pages(br#"{"uri":"spotify:search:b","pages":[]}"#,"spotify:search:a").is_err())?;
    check(root_pages(&vec![b' ';MAX_BODY+1],"spotify:search:a").is_err())?;
    let entries=(1u32..=257).map(|index|json!({"uri":format!("spotify:track:{}",SpotifyId{id:u128::from(index)}.to_base62().unwrap())})).collect::<Vec<_>>();
    check(root_pages(&serde_json::to_vec(&json!({"uri":"spotify:search:a","pages":[{"tracks":entries}]})).map_err(|_|fail(PHASE,3))?,"spotify:search:a").is_err())?;
    let duplicate=format!("spotify:track:{}",SpotifyId{id:1}.to_base62().map_err(|_|fail(PHASE,3))?);
    check(continuation_page(&serde_json::to_vec(&json!({"tracks":[{"uri":duplicate},{"uri":duplicate}]})).map_err(|_|fail(PHASE,3))?).is_err())?;
    let mut native_next_link_body_validated=false;
    let mut cancel:Cancellation=Box::pin(std::future::pending());let mut source=Generated::default();
    let root=Root::Search("a".into());let instance="a".repeat(32);let mut generation=1;
    let binding=Binding{instance:instance.clone(),generation,account:Zeroizing::new("disc-fixture".into())};
    // Exercise actual Cursor fetch/advance semantics, not only parser equality:
    // an empty continuation still owns its next link, while explicit empty
    // tracks without any link is terminal. Cycles and cancellation cannot
    // manufacture terminal success from the same empty continuation shape.
    let empty_root=|target:&str|->Result<VecDeque<Page>> {
        let body=serde_json::to_vec(&json!({"uri":"spotify:search:a","pages":[{"pageUrl":target}]})).map_err(|_|fail(PHASE,3))?;
        root_pages(&body,"spotify:search:a")
    };
    let mut chain_source=Generated::default();
    let mut chain=Cursor::new(empty_root("hm://fixture/empty")?);
    for index in 1u128..=5 {
        check(chain.take(&mut Source::Generated(&mut chain_source,WINDOW_REQUESTS),&binding,&mut native_next_link_body_validated,&mut cancel).await?
            ==Some(format!("spotify:track:{}",SpotifyId{id:index}.to_base62().map_err(|_|fail(PHASE,3))?)))?;
    }
    check(chain_source.requests==2&&chain.more(&mut Source::Generated(&mut chain_source,WINDOW_REQUESTS),&binding,&mut native_next_link_body_validated,&mut cancel).await?)?;
    let mut terminal=Cursor::new(empty_root("hm://fixture/terminal")?);
    check(terminal.take(&mut Source::Generated(&mut chain_source,WINDOW_REQUESTS),&binding,&mut native_next_link_body_validated,&mut cancel).await?.is_none())?;
    check(chain_source.requests==3&&!terminal.more(&mut Source::Generated(&mut chain_source,WINDOW_REQUESTS),&binding,&mut native_next_link_body_validated,&mut cancel).await?)?;
    let mut empty_cycle_source=Generated{cycle:true,..Default::default()};
    let mut empty_cycle=Cursor::new(empty_root("hm://fixture/empty")?);
    check(empty_cycle.take(&mut Source::Generated(&mut empty_cycle_source,WINDOW_REQUESTS),&binding,&mut native_next_link_body_validated,&mut cancel).await.is_err())?;
    let mut empty_stalled_source=Generated{delay:Duration::from_secs(1),..Default::default()};
    let mut empty_stalled=Cursor::new(empty_root("hm://fixture/empty")?);
    let mut empty_cancel:Cancellation=Box::pin(async {tokio::time::sleep(Duration::from_millis(10)).await;Ok(())});
    check(empty_stalled.take(&mut Source::Generated(&mut empty_stalled_source,WINDOW_REQUESTS),&binding,&mut native_next_link_body_validated,&mut empty_cancel).await.is_err())?;
    check(empty_stalled_source.requests==1)?;
    // Loaded inline page_url must not be fetched. The next inline page is
    // unresolved; it must be fetched before its successor is considered.
    let body=serde_json::to_vec(&json!({"uri":"spotify:search:a","pages":[
        {"pageUrl":"hm://fixture/page/0","nextPageUrl":"hm://fixture/page/0","tracks":[{"uri":duplicate}]},
        {"pageUrl":"hm://fixture/page/12","nextPageUrl":"hm://fixture/page/24"}]})).map_err(|_|fail(PHASE,3))?;
    let mut cursor=Cursor::new(root_pages(&body,"spotify:search:a")?);
    let before=source.requests;
    check(cursor.take(&mut Source::Generated(&mut source,WINDOW_REQUESTS),&binding,&mut native_next_link_body_validated,&mut cancel).await?==Some(duplicate))?;
    check(source.requests==before)?;
    let next=cursor.take(&mut Source::Generated(&mut source,WINDOW_REQUESTS),&binding,&mut native_next_link_body_validated,&mut cancel).await?;
    check(next==Some(format!("spotify:track:{}",SpotifyId{id:13}.to_base62().map_err(|_|fail(PHASE,3))?))&&source.requests==before+1)?;
    for _ in 0..12{cursor.take(&mut Source::Generated(&mut source,WINDOW_REQUESTS),&binding,&mut native_next_link_body_validated,&mut cancel).await?;}
    check(source.requests==before+2)?;
    let first=generated(&mut source,root.clone(),instance.clone(),generation,None,None,0,&mut cancel).await?;
    check(first.rows.len()==ROWS&&first.has_more&&first.offset==0)?;let mut pager=first.pager;
    for offset in (20..=300).step_by(20) {
        let previous=generation;generation+=1;
        let result=generated(&mut source,root.clone(),instance.clone(),generation,Some(&pager),Some(previous),offset,&mut cancel).await?;
        check(result.rows.len()==ROWS&&result.has_more&&result.offset==offset&&result.pager.retained_checkpoints()<=HISTORY)?;pager=result.pager;
    }
    // Descend beyond the eight-checkpoint ring. The root must be fetched again.
    let before=source.root_requests;
    for offset in (100..300).step_by(20).rev() {
        let previous=generation;generation+=1;
        let result=generated(&mut source,root.clone(),instance.clone(),generation,Some(&pager),Some(previous),offset,&mut cancel).await?;
        check(result.rows[0].uri==format!("spotify:track:{}",SpotifyId{id:u128::from(offset+1)}.to_base62().map_err(|_|fail(PHASE,3))?))?;
        pager=result.pager;
    }
    check(source.root_requests>before)?;
    check(generated(&mut source,root.clone(),instance.clone(),generation+1,Some(&pager),Some(generation-1),80,&mut cancel).await.is_err())?;
    check(generated(&mut source,root.clone(),"b".repeat(32),generation+1,Some(&pager),Some(generation),80,&mut cancel).await.is_err())?;
    for offset in (120..=340).step_by(20){
        let previous=generation;generation+=1;
        let result=generated(&mut source,root.clone(),instance.clone(),generation,Some(&pager),Some(previous),offset,&mut cancel).await?;
        check(result.rows.len()==ROWS&&result.has_more==(offset<340))?;pager=result.pager;
    }
    check(generated(&mut source,root.clone(),instance.clone(),generation+1,Some(&pager),Some(generation),360,&mut cancel).await.is_err())?;
    for offset in (160..340).step_by(20).rev(){
        let previous=generation;generation+=1;
        pager=generated(&mut source,root.clone(),instance.clone(),generation,Some(&pager),Some(previous),offset,&mut cancel).await?.pager;
    }
    // A deep Previous repopulates the checkpoint ring. Force the miss these
    // two checks require so they actually exercise cancellation and shrinkage.
    pager.history.clear();
    source.delay=Duration::from_secs(1);
    let mut replay_cancel:Cancellation=Box::pin(async {tokio::time::sleep(Duration::from_millis(10)).await;Ok(())});
    check(generated(&mut source,root.clone(),instance.clone(),generation+1,Some(&pager),Some(generation),140,&mut replay_cancel).await.is_err())?;
    check(pager.offset==160&&pager.binding.generation==generation&&pager.retained_checkpoints()<=HISTORY)?;
    source.delay=Duration::ZERO;
    source.total=140;
    let shrunk=generated(&mut source,root.clone(),instance.clone(),generation+1,Some(&pager),Some(generation),140,&mut cancel).await;
    check(shrunk.as_ref().is_err_and(|error|error.phase=="catalog_page_replay_changed"&&error.kind==9))?;
    check(pager.offset==160&&pager.binding.generation==generation)?;
    source.total=360;
    let mut empty=Generated{empty:true,..Default::default()};
    let result=generated(&mut empty,root.clone(),instance.clone(),1,None,None,0,&mut cancel).await?;
    check(result.rows.is_empty()&&!result.has_more)?;
    let mut cycling=Generated{cycle:true,..Default::default()};
    check(generated(&mut cycling,root.clone(),instance.clone(),1,None,None,0,&mut cancel).await.is_err())?;
    let mut stalled=Generated{delay:Duration::from_secs(1),..Default::default()};
    let mut canceled:Cancellation=Box::pin(async {tokio::time::sleep(Duration::from_millis(10)).await;Ok(())});
    check(generated(&mut stalled,root,instance,1,None,None,0,&mut canceled).await.is_err())?;
    drop(check);Ok(checks)
}


#[cfg(all(feature = "offline-native-catalog-test", not(test)))]
compile_error!("offline-native-catalog-test is permitted only for test compilation");

// Synthetic Native HTTP cases only. Actor publication and provider behavior
// remain separate gates. A true witness may come solely from lookahead.
#[cfg(all(test, feature = "offline-native-catalog-test"))]
mod offline_native_http_tests {
    include!("discovery_http_fixtures.rs");
    include!("library_filter_http_fixtures.rs");
    use super::*;
    use hyper::{Request, StatusCode};
    use librespot_core::{config::SessionConfig, http_client::offline_http::{Control, Event, HoldPoint, Reply, Script, Step}};
    use librespot_protocol::{
        clienttoken_http::{ClientTokenRequest, ClientTokenRequestType, ClientTokenResponse, ClientTokenResponseType},
        login5::{LoginOk, LoginRequest, LoginResponse, login_request::Login_method, login_response::Response},
        entity_extension_data::{EntityExtensionData, EntityExtensionDataHeader},
        extended_metadata::{EntityExtensionDataArray, EntityExtensionDataArrayHeader},
        metadata::Artist,
    };
    use std::{future::{Future, poll_fn}, pin::Pin, task::Poll};
    use tokio::sync::oneshot;

    const USER: &str = "disc-offline-account";
    const DEVICE: &str = "disc-offline-device";
    use crate::protocol::CLIENT_ID;
    const CLIENT_TOKEN: &str = "disc-synthetic-client-token";
    const ACCESS_TOKEN: &str = "disc-synthetic-access-token";
    const CREDENTIAL: &[u8] = b"disc-synthetic-credential";
    const AP: &str = "https://spclient.wg.spotify.com";

    fn uri(index: u128) -> String {
        format!("spotify:track:{}", SpotifyId { id: index }.to_base62().unwrap())
    }
    fn origin_matches(request: &Request<Bytes>, origin: &str) -> bool {
        let Ok(expected) = origin.parse::<hyper::Uri>() else { return false; };
        request.uri().scheme_str() == expected.scheme_str()
            && request.uri().authority() == expected.authority()
            && request.headers().get("host").and_then(|v| v.to_str().ok())
                == request.uri().authority().map(|a| a.as_str())
    }
    fn check_apresolve(request: &Request<Bytes>) -> bool {
        origin_matches(request, "https://apresolve.spotify.com")
            && request.method() == "GET"
            && request.uri().path_and_query().map(|v| v.as_str())
                == Some("/?type=accesspoint&type=dealer&type=spclient")
            && request.body().is_empty()
    }
    fn check_client_token(request: &Request<Bytes>) -> bool {
        if !origin_matches(request, "https://clienttoken.spotify.com")
            || request.method() != "POST" || request.uri().path() != "/v1/clienttoken"
            || request.uri().query().is_some()
            || request.headers().get("accept").and_then(|v| v.to_str().ok()) != Some("application/x-protobuf") {
            return false;
        }
        let Ok(message) = ClientTokenRequest::parse_from_bytes(request.body()) else { return false; };
        let data = message.client_data();
        message.request_type.enum_value() == Ok(ClientTokenRequestType::REQUEST_CLIENT_DATA_REQUEST)
            && message.has_client_data() && data.client_id == CLIENT_ID
            && !data.client_version.is_empty() && data.has_connectivity_sdk_data()
            && data.connectivity_sdk_data().device_id == DEVICE
        // Platform fields intentionally vary; they are not byte-stable evidence.
    }
    fn check_login(request: &Request<Bytes>) -> bool {
        if !origin_matches(request, "https://login5.spotify.com")
            || request.method() != "POST" || request.uri().path() != "/v3/login"
            || request.uri().query().is_some()
            || request.headers().get("accept").and_then(|v| v.to_str().ok()) != Some("application/x-protobuf")
            || request.headers().get("client-token").and_then(|v| v.to_str().ok()) != Some(CLIENT_TOKEN) {
            return false;
        }
        let Ok(message) = LoginRequest::parse_from_bytes(request.body()) else { return false; };
        message.client_info.as_ref().is_some_and(|info| info.client_id == CLIENT_ID && info.device_id == DEVICE)
            && message.login_context.is_empty() && message.challenge_solutions.is_none()
            && matches!(message.login_method, Some(Login_method::StoredCredential(ref stored))
                if stored.username == USER && stored.data == CREDENTIAL)
    }
    fn catalog_headers(request: &Request<Bytes>, post: bool) -> bool {
        let media = if post { "application/x-protobuf" } else { "application/json" };
        origin_matches(request, AP)
            && request.method() == if post { "POST" } else { "GET" }
            && request.headers().get("authorization").and_then(|v| v.to_str().ok())
                == Some("Bearer disc-synthetic-access-token")
            && request.headers().get("client-token").and_then(|v| v.to_str().ok()) == Some(CLIENT_TOKEN)
            && request.headers().get("accept").and_then(|v| v.to_str().ok()) == Some(media)
            && request.headers().get("content-type").and_then(|v| v.to_str().ok()) == Some(media)
            && request.headers().get("content-length").and_then(|v| v.to_str().ok()).and_then(|v| v.parse::<usize>().ok())
                == Some(request.body().len())
    }
    fn check_root(request: &Request<Bytes>) -> bool {
        catalog_headers(request, false) && request.body().is_empty()
            && request.uri().path() == "/context-resolve/v1/spotify:search:offline"
            && request.uri().query().is_none()
    }
    fn check_continuation(request: &Request<Bytes>) -> bool {
        catalog_headers(request, false) && request.body().is_empty()
            && request.uri().path() == "/fixture/continuation" && request.uri().query().is_none()
    }
    fn check_metadata(request: &Request<Bytes>) -> bool {
        check_metadata_range::<0, ROWS>(request)
    }
    fn check_metadata_range<const OFFSET: usize, const COUNT: usize>(request: &Request<Bytes>) -> bool {
        if !catalog_headers(request, true) || request.uri().path() != "/extended-metadata/v0/extended-metadata" {
            return false;
        }
        let Ok(url) = Url::parse(&request.uri().to_string()) else { return false; };
        let pairs: Vec<_> = url.query_pairs().collect();
        if pairs.len() != 3 || pairs[0].0 != "product" || pairs[0].1 != "0"
            || pairs[1].0 != "country" || pairs[1].1 != "" || pairs[2].0 != "salt"
            || pairs[2].1.is_empty() || !pairs[2].1.bytes().all(|b| b.is_ascii_digit())
            || pairs[2].1.parse::<u32>().is_err() { return false; }
        let Ok(message) = BatchedEntityRequest::parse_from_bytes(request.body()) else { return false; };
        message.header.is_none() && message.entity_request.len() == COUNT
            && message.entity_request.iter().enumerate().all(|(index, entity)|
                entity.entity_uri == uri((OFFSET + index + 1) as u128) && entity.query.len() == 1
                && entity.query[0].extension_kind.enum_value() == Ok(ExtensionKind::TRACK_V4)
                && entity.query[0].etag.is_empty())
    }
    fn step(origin: &str, check: fn(&Request<Bytes>) -> bool, reply: Reply) -> Step {
        Step { origin: origin.parse().unwrap(), check, reply }
    }
    fn bootstrap() -> Vec<Step> {
        let mut client = ClientTokenResponse::new();
        client.response_type = EnumOrUnknown::new(ClientTokenResponseType::RESPONSE_GRANTED_TOKEN_RESPONSE);
        let granted = client.mut_granted_token();
        granted.token = CLIENT_TOKEN.into();
        granted.expires_after_seconds = 3600;
        granted.refresh_after_seconds = 3600;
        let mut login = LoginResponse::new();
        login.response = Some(Response::Ok(LoginOk {
            username: USER.into(), access_token: ACCESS_TOKEN.into(), stored_credential: CREDENTIAL.into(),
            access_token_expires_in: 3600, ..Default::default()
        }));
        vec![
            step("https://apresolve.spotify.com", check_apresolve,
                Reply::ok(Bytes::from_static(br#"{"accesspoint":["ap.spotify.com:443"],"dealer":["dealer.spotify.com:443"],"spclient":["spclient.wg.spotify.com:443"]}"#))),
            step("https://clienttoken.spotify.com", check_client_token, Reply::ok(Bytes::from(client.write_to_bytes().unwrap()))),
            step("https://login5.spotify.com", check_login, Reply::ok(Bytes::from(login.write_to_bytes().unwrap()))),
        ]
    }
    fn root_body(count: usize, next: bool) -> Bytes {
        let tracks: Vec<_> = (1..=count).map(|index| json!({"uri": uri(index as u128)})).collect();
        let mut page = json!({"tracks": tracks});
        if next { page["nextPageUrl"] = json!("hm://fixture/continuation"); }
        Bytes::from(serde_json::to_vec(&json!({"uri":"spotify:search:offline","pages":[page]})).unwrap())
    }
    fn continuation_body(start: usize, end: usize) -> Bytes {
        let tracks: Vec<_> = (start..=end).map(|index| json!({"uri": uri(index as u128)})).collect();
        Bytes::from(serde_json::to_vec(&json!({"tracks":tracks})).unwrap())
    }
    fn metadata_body() -> Bytes {
        metadata_range(0, ROWS)
    }
    fn metadata_range(offset: usize, count: usize) -> Bytes {
        let mut response = BatchedExtensionResponse::new();
        let mut array = EntityExtensionDataArray::new();
        array.extension_kind = EnumOrUnknown::new(ExtensionKind::TRACK_V4);
        array.header = protobuf::MessageField::some(EntityExtensionDataArrayHeader { provider_error_status: 200, ..Default::default() });
        for index in offset + 1..=offset + count {
            let mut track = Track::new();
            track.set_gid(SpotifyId { id: index as u128 }.to_raw().to_vec());
            track.set_name(format!("Offline track {index}"));
            let mut artist = Artist::new(); artist.set_name("Offline artist".into()); track.artist.push(artist);
            let mut entity = EntityExtensionData::new(); entity.entity_uri = uri(index as u128);
            entity.header = protobuf::MessageField::some(EntityExtensionDataHeader { status_code: 200, ..Default::default() });
            entity.extension_data = protobuf::MessageField::some(protobuf::well_known_types::any::Any {
                type_url: format!("type.googleapis.com/{}", Track::descriptor().full_name()),
                value: track.write_to_bytes().unwrap(), ..Default::default()
            });
            array.extension_data.push(entity);
        }
        response.extended_metadata.push(array);
        Bytes::from(response.write_to_bytes().unwrap())
    }
    fn session(steps: Vec<Step>) -> (Session, Control) {
        let (script, control) = Script::new(steps).unwrap();
        let mut config = SessionConfig::default(); config.device_id = DEVICE.into(); config.client_id = CLIENT_ID.into();
        let session = Session::new_offline_http(config, script).unwrap();
        session.set_username(USER); session.set_auth_data(CREDENTIAL);
        (session, control)
    }
    const WAIT_LIMIT: Duration = Duration::from_secs(30);
    #[derive(Default)]
    struct StepAccounting {
        accepted: bool,
        held: Option<HoldPoint>,
        released: bool,
        response_complete: bool,
        body_error: bool,
        disconnected: bool,
    }
    struct EventAccounting {
        requests: usize,
        steps: Vec<StepAccounting>,
        expected_cancel: Option<(usize, HoldPoint)>,
        expected_disconnect_observed: bool,
    }
    impl EventAccounting {
        fn new(steps: usize, expected_cancel: Option<(usize, HoldPoint)>) -> Self {
            assert!(steps > 0 && steps <= 256);
            assert!(expected_cancel.is_none_or(|(step, _)| step < steps));
            Self { requests: 0,
                steps: std::iter::repeat_with(StepAccounting::default).take(steps).collect(),
                expected_cancel, expected_disconnect_observed: false }
        }
        fn accepted_step(&mut self, step: usize) -> &mut StepAccounting {
            assert!(step < self.steps.len(), "unknown event step");
            let record = &mut self.steps[step];
            assert!(record.accepted && !record.disconnected, "event for unaccepted or disconnected step");
            record
        }
    }
    fn count_event(event: Event, accounting: &mut EventAccounting) {
        match event {
            Event::Connected { step } => {
                assert!(step < accounting.steps.len(), "unknown connection step");
            },
            Event::Request { step } => {
                assert_eq!(step, accounting.requests);
                assert!(step < accounting.steps.len(), "unknown request step");
                let record = &mut accounting.steps[step];
                assert!(!record.accepted && !record.disconnected, "duplicate request");
                record.accepted = true; accounting.requests += 1;
            },
            Event::Held { step, point } => {
                let record = accounting.accepted_step(step);
                assert!(record.held.is_none() && !record.response_complete && !record.body_error,
                    "duplicate or late hold");
                record.held = Some(point);
            },
            Event::Released { step, point } => {
                let record = accounting.accepted_step(step);
                assert!(record.held == Some(point) && !record.released
                    && !record.response_complete && !record.body_error, "unknown or late release");
                record.released = true;
            },
            Event::ResponseComplete { step } | Event::BodyError { step } => {
                assert!(accounting.expected_cancel.is_none_or(|(cancelled, _)| cancelled != step),
                    "declared cancellation completed instead");
                let body_error = matches!(event, Event::BodyError { .. });
                let record = accounting.accepted_step(step);
                assert!(!record.response_complete && !record.body_error, "duplicate completion");
                assert!(record.held.is_none() || record.released, "completion at unreleased hold");
                record.response_complete = !body_error; record.body_error = body_error;
            },
            Event::Disconnected { step, expected } => {
                assert!(expected, "unexpected disconnect");
                let expected_cancel = accounting.expected_cancel.filter(|(cancelled, _)| *cancelled == step);
                let record = accounting.accepted_step(step);
                if let Some((_, point)) = expected_cancel {
                    assert!(record.held == Some(point) && !record.released
                        && !record.response_complete && !record.body_error,
                        "cancellation disconnect lacks its unreleased hold");
                    record.disconnected = true;
                    assert!(!accounting.expected_disconnect_observed, "duplicate cancellation disconnect");
                    accounting.expected_disconnect_observed = true;
                } else {
                    assert!(record.response_complete || record.body_error,
                        "ordinary disconnect precedes observed completion");
                    record.disconnected = true;
                }
            },
            Event::BodyPolled { step, .. } => { let _ = accounting.accepted_step(step); },
            Event::Failure(error) => panic!("script failure: {error:?} after {} accepted requests", accounting.requests),
        }
    }
    async fn drive<F: Future>(operation: Pin<&mut F>, control: &mut Control, accounting: &mut EventAccounting) -> F::Output {
        let mut operation = operation;
        tokio::time::timeout(WAIT_LIMIT, async {
            loop {
                tokio::select! { biased;
                    event = control.next_event() => count_event(event.expect("event channel closed"), accounting),
                    value = operation.as_mut() => return value,
                }
            }
        }).await.expect("Native/script drive timeout")
    }
    fn drain(control: &mut Control, accounting: &mut EventAccounting) {
        while let Some(event) = control.try_next_event() { count_event(event, accounting); }
        // Absence of a late ordinary disconnect is neither success nor failure;
        // finish owns the underlying complete/script/task accounting decision.
    }
    async fn complete(root: Bytes, continuation: Option<Reply>, metadata: bool, expected: usize) -> Result<Window> {
        let mut steps = bootstrap(); steps.push(step(AP, check_root, Reply::ok(root)));
        if let Some(reply) = continuation { steps.push(step(AP, check_continuation, reply)); }
        if metadata { steps.push(step(AP, check_metadata, Reply::ok(metadata_body()))); }
        let (session, mut control) = session(steps);
        let mut cancel: Cancellation = Box::pin(std::future::pending());
        let mut accounting = EventAccounting::new(expected, None);
        let result = {
            let mut operation = Box::pin(native(&session, Root::Search("offline".into()), "a".repeat(32), 1, None, None, 0, &mut cancel));
            drive(operation.as_mut(), &mut control, &mut accounting).await
        };
        drain(&mut control, &mut accounting);
        let finished = tokio::time::timeout(WAIT_LIMIT, control.finish()).await.expect("script finish timeout");
        session.shutdown();
        assert!(finished.is_ok(), "script finish failed: {finished:?}");
        assert_eq!(accounting.requests, expected);
        result
    }
    fn collection_headers(request:&Request<Bytes>,path:&str)->bool {
        origin_matches(request,AP) && request.method()=="POST" && request.uri().path()==path
            && request.headers().get("authorization").and_then(|v|v.to_str().ok())==Some("Bearer disc-synthetic-access-token")
            && request.headers().get("client-token").and_then(|v|v.to_str().ok())==Some(CLIENT_TOKEN)
            && ["accept","content-type"].into_iter().all(|key|request.headers().get(key).and_then(|v|v.to_str().ok())==Some("application/vnd.collection-v2.spotify.proto"))
    }
    fn check_collection_write(request:&Request<Bytes>)->bool {
        use librespot_protocol::collection2v2::WriteRequest;
        if !collection_headers(request,"/collection/v2/write"){return false;}
        let Ok(value)=WriteRequest::parse_from_bytes(request.body()) else{return false;};
        value.username==USER && value.set=="collection" && value.items.len()==1 && value.items[0].uri==uri(1)
            && (value.items[0].is_removed && value.items[0].added_at==0 || !value.items[0].is_removed && value.items[0].added_at>0)
    }
    fn check_collection_contains(request:&Request<Bytes>)->bool {
        use librespot_protocol::collection2v2::ContainsRequest;
        if !collection_headers(request,"/collection/v2/contains"){return false;}
        let Ok(value)=ContainsRequest::parse_from_bytes(request.body()) else{return false;};
        value.username==USER && value.set=="collection" && value.items.len()==1 && value.items[0].uri==uri(1)
    }
    async fn collection_case(saved:bool,status:StatusCode,confirmed:bool) {
        use librespot_protocol::collection2v2::ContainsResponse;
        let mut steps=bootstrap();steps.push(step(AP,check_collection_write,Reply::response(status,vec![])));
        let expected=if status==StatusCode::OK {
            steps.push(step(AP,check_collection_contains,Reply::ok(Bytes::from(ContainsResponse{found:vec![confirmed],..Default::default()}.write_to_bytes().unwrap()))));5
        }else{4};
        let (session,mut control)=session(steps);let mut cancel:Cancellation=Box::pin(std::future::pending());
        let mut accounting=EventAccounting::new(expected,None);
        let result={let track=uri(1);let mut operation=Box::pin(super::super::collection::save(&session,&track,saved,&mut cancel));
            drive(operation.as_mut(),&mut control,&mut accounting).await};
        drain(&mut control,&mut accounting);let finished=control.finish().await;session.shutdown();assert!(finished.is_ok());
        if status==StatusCode::FORBIDDEN {assert!(matches!(result,Err(e) if e.phase=="collection_forbidden"));}
        else if saved!=confirmed {assert!(matches!(result,Err(e) if e.phase=="collection_unconfirmed"));}
        else {assert!(result.is_ok());}
        assert_eq!(accounting.requests,expected);
    }
    #[tokio::test(flavor="current_thread",start_paused=true)]
    async fn v8_collection_login5_write_and_confirm_add_remove() {
        collection_case(true,StatusCode::OK,true).await;collection_case(false,StatusCode::OK,false).await;
    }
    #[tokio::test(flavor="current_thread",start_paused=true)]
    async fn v8_collection_refusal_and_unconfirmed_write_never_succeed() {
        collection_case(true,StatusCode::FORBIDDEN,false).await;collection_case(true,StatusCode::OK,false).await;
    }
    fn check_liked_root(request:&Request<Bytes>)->bool {
        catalog_headers(request,false) && request.body().is_empty() && request.uri().query().is_none()
            && request.uri().path()==format!("/context-resolve/v1/spotify:user:{USER}:collection")
    }
    #[tokio::test(flavor="current_thread",start_paused=true)]
    async fn v8_liked_repeat_context_reloads_native_root_and_preserves_fence() {
        let mut root:Value=serde_json::from_slice(&root_body(ROWS,false)).unwrap();
        root["uri"]=format!("spotify:user:{USER}:collection").into();
        let root=Bytes::from(serde_json::to_vec(&root).unwrap());
        let mut steps=bootstrap();
        for _ in 0..2 {
            steps.push(step(AP,check_liked_root,Reply::ok(root.clone())));
            steps.push(step(AP,check_metadata,Reply::ok(metadata_body())));
        }
        let (session,mut control)=session(steps);let mut cancel:Cancellation=Box::pin(std::future::pending());
        let mut accounting=EventAccounting::new(7,None);
        let result={let mut operation=Box::pin(async {
            let initial=native(&session,Root::Collection,"a".repeat(32),7,None,None,0,&mut cancel).await?;
            assert_eq!(initial.rows.len(),20);assert!(!initial.has_more);
            let restarted=initial.pager.queue_restart(&session,&mut cancel).await?;
            assert_eq!(restarted.rows.len(),20);assert_eq!(restarted.offset,0);assert!(!restarted.has_more);
            assert_eq!(restarted.pager.binding.generation,8);assert_eq!(initial.pager.binding.generation,7);
            Ok::<_,Failure>(())
        });drive(operation.as_mut(),&mut control,&mut accounting).await};
        drain(&mut control,&mut accounting);let finished=control.finish().await;session.shutdown();
        assert!(finished.is_ok());assert!(result.is_ok());assert_eq!(accounting.requests,7);
    }
    fn assert_rows(window: &Window) {
        assert_eq!(window.rows.len(), ROWS); assert_eq!(window.offset, 0);
        for (index, row) in window.rows.iter().enumerate() {
            assert_eq!(row.uri, uri(index as u128 + 1));
            assert_eq!(row.title, format!("Offline track {}", index + 1));
            assert_eq!(row.artist, "Offline artist");
        }
    }
    #[tokio::test(flavor = "current_thread", start_paused = true)]
    async fn native_continuation_fills_rows() {
        let window = match complete(root_body(2, true), Some(Reply::ok(continuation_body(3, ROWS))), true, 6).await {
            Ok(window) => window, Err(_) => panic!("Native fill failed"),
        };
        assert_rows(&window); assert!(!window.has_more); assert!(window.native_next_link_body_validated);
    }
    #[tokio::test(flavor = "current_thread", start_paused = true)]
    async fn native_continuation_lookahead_only() {
        let window = match complete(root_body(ROWS, true), Some(Reply::ok(continuation_body(ROWS+1, ROWS+1))), true, 6).await {
            Ok(window) => window, Err(_) => panic!("Native lookahead failed"),
        };
        assert_rows(&window); assert!(window.has_more); assert!(window.native_next_link_body_validated);
        // All displayed rows were inline in the root. The witness is not row provenance.
    }
    #[tokio::test(flavor = "current_thread", start_paused = true)]
    async fn native_root_only_witness_false() {
        let window = match complete(root_body(ROWS, false), None, true, 5).await {
            Ok(window) => window, Err(_) => panic!("Native root-only failed"),
        };
        assert_rows(&window); assert!(!window.has_more); assert!(!window.native_next_link_body_validated);
    }
    #[tokio::test(flavor = "current_thread", start_paused = true)]
    async fn native_continuation_non200_fails() {
        let result = complete(root_body(ROWS, true), Some(Reply::response(StatusCode::SERVICE_UNAVAILABLE, Vec::new())), false, 5).await;
        assert!(matches!(result, Err(error) if error.phase == PHASE && error.kind == 7));
    }
    #[tokio::test(flavor = "current_thread", start_paused = true)]
    async fn native_continuation_65537_chunk_fails_limited() {
        let result = complete(root_body(ROWS, true), Some(Reply::response(StatusCode::OK, vec![Bytes::from(vec![b' '; 65537])])), false, 5).await;
        assert!(matches!(result, Err(error) if error.phase == PHASE && error.kind == 8));
    }
    #[tokio::test(flavor = "current_thread", start_paused = true)]
    async fn native_continuation_malformed_fails() {
        let result = complete(root_body(ROWS, true), Some(Reply::ok(Bytes::from_static(b"{"))), false, 5).await;
        assert!(matches!(result, Err(error) if error.phase == PHASE && error.kind == 3));
    }
    #[tokio::test(flavor = "current_thread", start_paused = true)]
    async fn native_continuation_gid_identity_fails() {
        let body = json!({"tracks":[{"uri":uri(6),"gid":openssl::base64::encode_block(&SpotifyId{id:7}.to_raw())}]});
        let result = complete(root_body(ROWS, true), Some(Reply::ok(Bytes::from(serde_json::to_vec(&body).unwrap()))), false, 5).await;
        assert!(matches!(result, Err(error) if error.phase == "catalog_page_identity" && error.kind == 9));
    }
    async fn cancel_held(metadata: bool, point: HoldPoint) {
        let mut steps = bootstrap(); steps.push(step(AP, check_root, Reply::ok(root_body(ROWS, true))));
        let held_step = if metadata {
            steps.push(step(AP, check_continuation, Reply::ok(continuation_body(ROWS+1, ROWS+1))));
            steps.push(step(AP, check_metadata, Reply::ok(metadata_body()).expect_cancel(point))); 5
        } else {
            steps.push(step(AP, check_continuation, Reply::ok(continuation_body(ROWS+1, ROWS+1)).expect_cancel(point))); 4
        };
        let expected = held_step + 1;
        let (session, mut control) = session(steps);
        let (send, receive) = oneshot::channel();
        let mut cancellation: Cancellation = Box::pin(async move {
            receive.await.map_err(|_| std::io::Error::other("cancel channel dropped"))?; Ok(())
        });
        let mut accounting = EventAccounting::new(expected, Some((held_step, point)));
        let result = {
            let mut operation = Box::pin(native(&session, Root::Search("offline".into()), "a".repeat(32), 1, None, None, 0, &mut cancellation));
            tokio::time::timeout(WAIT_LIMIT, async {
                loop {
                    tokio::select! { biased;
                        event = control.next_event() => {
                            let event = event.expect("event channel closed before hold");
                            let reached = matches!(&event, Event::Held{step, point: actual}
                                if *step == held_step && *actual == point);
                            count_event(event, &mut accounting);
                            if reached { break; }
                        },
                        _ = operation.as_mut() => panic!("Native completed before hold"),
                    }
                }
            }).await.expect("held-response event timeout");
            poll_fn(|cx| match operation.as_mut().poll(cx) {
                Poll::Pending => Poll::Ready(()), Poll::Ready(_) => panic!("Native not pending at held response"),
            }).await;
            send.send(()).expect("cancel receiver disappeared");
            drive(operation.as_mut(), &mut control, &mut accounting).await
        }; // Drop Native; a matching disconnect may already have been recorded.
        tokio::time::timeout(WAIT_LIMIT, async {
            while !accounting.expected_disconnect_observed {
                let event = control.next_event().await.expect("missing expected disconnect");
                count_event(event, &mut accounting);
            }
        }).await.expect("natural cancellation disconnect timeout");
        drain(&mut control, &mut accounting);
        // The observed client disconnect precedes finish-generated teardown.
        assert!(accounting.expected_disconnect_observed);
        let finished = tokio::time::timeout(WAIT_LIMIT, control.finish()).await.expect("script finish timeout");
        session.shutdown();
        assert!(finished.is_ok(), "cancellation finish failed: {finished:?}");
        assert_eq!(accounting.requests, expected);
        assert!(matches!(result, Err(error) if error.kind == 1
            && error.phase == if metadata { "catalog_metadata" } else { PHASE }));
    }
    #[tokio::test(flavor = "current_thread", start_paused = true)]
    async fn native_cancel_held_continuation_headers() { cancel_held(false, HoldPoint::Headers).await; }
    #[tokio::test(flavor = "current_thread", start_paused = true)]
    async fn native_cancel_held_continuation_body() { cancel_held(false, HoldPoint::Body(0)).await; }
    #[tokio::test(flavor = "current_thread", start_paused = true)]
    async fn native_cancel_held_metadata_body() { cancel_held(true, HoldPoint::Body(0)).await; }
}

#[cfg(test)]
mod geometry_tests {
    use super::*;
    fn parsed(value: Value) -> VecDeque<Page> {
        root_pages(&serde_json::to_vec(&value).unwrap(),"spotify:search:a")
            .unwrap_or_else(|_| panic!("validated geometry fixture"))
    }
    #[test]
    fn geometry_counts_only_eligible_inline_tracks_and_last_link() {
        let mut pages=parsed(json!({"uri":"spotify:search:a","pages":[
            {"tracks":[{"uri":"spotify:track:0000000000000000000001"},{"uri":"spotify:episode:private"}],"next_page_url":"hm://fixture/ignored"},
            {"tracks":[{"uri":"spotify:track:0000000000000000000002"}],"next_page_url":"hm://fixture/next"}]}));
        let geometry=RootGeometry::capture(&pages);
        assert_eq!(serde_json::to_value(geometry).unwrap(),json!({"eligible_inline_tracks":2,"root_page_count":2,
            "last_page_next_link":true,"unresolved_page_hydration":false}));
        pages.clear(); // Later cursor consumption cannot change this copied snapshot.
        assert_eq!(geometry.eligible_inline_tracks,2);
        let pages=parsed(json!({"uri":"spotify:search:a","pages":[
            {"tracks":[],"next_page_url":"hm://fixture/ignored"},{"tracks":[]}]}));
        assert!(!RootGeometry::capture(&pages).last_page_next_link);
    }
    #[test]
    fn geometry_unresolved_page_hydration_and_new_root_are_distinct() {
        let pages=parsed(json!({"uri":"spotify:search:a","pages":[
            {"tracks":[],"page_url":"hm://fixture/current","next_page_url":"hm://fixture/next"}]}));
        let geometry=RootGeometry::capture(&pages);
        assert_eq!(geometry.eligible_inline_tracks,0);assert!(geometry.unresolved_page_hydration);
        assert!(geometry.last_page_next_link);
        let empty=RootGeometry::capture(&parsed(json!({"uri":"spotify:search:a","pages":[]})));
        assert_eq!(empty.root_page_count,0);assert!(!empty.unresolved_page_hydration && !empty.last_page_next_link);
        assert!(root_pages(br#"{"uri":"spotify:search:wrong","pages":[]}"#,"spotify:search:a").is_err());
    }
}

#[cfg(test)]
mod v8_window_tests {
    use super::*;
    #[tokio::test(flavor="current_thread")]
    async fn v8_search_and_liked_continue_to_terminal_with_fencing_and_bounded_history() {
        crate::host_only(true).ok().expect("offline host");
        for root in [Root::Search("v8".into()),Root::Collection] {
            let mut source=Generated{total:61,..Default::default()};let mut cancel:Cancellation=Box::pin(std::future::pending());
            let instance="a".repeat(32);let mut generation=1;
            let mut result=generated(&mut source,root.clone(),instance.clone(),generation,None,None,0,&mut cancel).await.ok().unwrap();
            for offset in [0,20,40,60] {
                if offset>0 {generation+=1;result=generated(&mut source,root.clone(),instance.clone(),generation,Some(&result.pager),Some(generation-1),offset,&mut cancel).await.ok().unwrap();}
                assert_eq!(result.offset,offset);assert_eq!(result.rows.len(),if offset==60{1}else{20});assert_eq!(result.has_more,offset<60);
                assert!(result.pager.retained_checkpoints()<=HISTORY);
            }
            assert!(generated(&mut source,root.clone(),instance.clone(),generation+1,Some(&result.pager),Some(generation),80,&mut cancel).await.is_err());
            assert!(generated(&mut source,root.clone(),"b".repeat(32),generation+1,Some(&result.pager),Some(generation),40,&mut cancel).await.is_err());
            assert!(generated(&mut source,root.clone(),instance.clone(),generation+1,Some(&result.pager),Some(generation-1),40,&mut cancel).await.is_err());
            result=generated(&mut source,root,instance,generation+1,Some(&result.pager),Some(generation),40,&mut cancel).await.ok().unwrap();
            assert_eq!(result.rows.len(),20);assert_eq!(result.offset,40);
        }
    }
}

#[cfg(test)]
mod replay_bound_tests {
    use super::*;
    async fn initial(source:&mut Generated)->Window {
        let mut cancel:Cancellation=Box::pin(std::future::pending());
        generated(source,Root::Collection,"a".repeat(32),1,None,None,0,&mut cancel).await.ok().unwrap()
    }
    async fn step(source:&mut Generated,prior:&Window,offset:u32)->Result<Window> {
        let mut cancel:Cancellation=Box::pin(std::future::pending());
        generated(source,Root::Collection,"a".repeat(32),prior.pager.binding.generation+1,
            Some(&prior.pager),Some(prior.pager.binding.generation),offset,&mut cancel).await
    }
    #[tokio::test(flavor="current_thread",start_paused=true)]
    async fn deep_previous_keeps_replayed_checkpoints_instead_of_replaying_each_press() {
        let mut source=Generated {total:600,..Default::default()};
        let mut window=initial(&mut source).await;
        for offset in (20..600).step_by(20) {window=step(&mut source,&window,offset).await.ok().unwrap();}
        for offset in (400..580).step_by(20).rev() {window=step(&mut source,&window,offset).await.ok().unwrap();}
        assert_eq!(window.offset,400);assert_eq!(source.root_requests,2);
        assert!(window.pager.history.len()<=HISTORY);
        let roots=source.root_requests;
        window=step(&mut source,&window,380).await.ok().unwrap();
        assert_eq!(window.offset,380);assert_eq!(source.root_requests,roots);
    }
    #[tokio::test(flavor="current_thread",start_paused=true)]
    async fn catalog_window_has_total_deadline_and_replay_request_cap() {
        let mut source=Generated {total:2000,..Default::default()};
        let mut window=initial(&mut source).await;
        for offset in (20..1200).step_by(20) {window=step(&mut source,&window,offset).await.ok().unwrap();}
        window.pager.history.clear();
        let before=source.requests;
        assert!(matches!(step(&mut source,&window,1160).await,Err(e) if e.kind==8));
        assert_eq!(source.requests-before,u32::from(WINDOW_REQUESTS));
        source.delay=Duration::from_secs(9);
        let start=tokio::time::Instant::now();
        assert!(matches!(step(&mut source,&window,1160).await,Err(e) if e.kind==4));
        assert_eq!(tokio::time::Instant::now()-start,Duration::from_secs(30));
    }
    #[tokio::test(flavor="current_thread",start_paused=true)]
    #[ignore = "host microbenchmark, run explicitly with --ignored --nocapture"]
    async fn deep_pager_snapshot_cost() {
        use std::hint::black_box;
        let mut source = Generated { total: 600, ..Default::default() };
        let mut window = initial(&mut source).await;
        for offset in (20..=500).step_by(20) {
            window = step(&mut source, &window, offset).await.ok().unwrap();
        }
        assert_eq!(window.pager.retained_checkpoints(), HISTORY);
        assert_eq!(window.pager.next.recent.len(), MAX_TRACKS);
        for _ in 0..5 {
            let start = std::time::Instant::now();
            for _ in 0..1000 {
                black_box(black_box(&window.pager).queue_snapshot());
            }
            eprintln!("1000 queue snapshots: {:?}", start.elapsed());
            let start = std::time::Instant::now();
            for _ in 0..1000 {
                black_box(black_box(&window.pager).clone());
            }
            eprintln!("1000 browser snapshots: {:?}", start.elapsed());
        }
    }

    #[tokio::test(flavor="current_thread",start_paused=true)]
    async fn queue_snapshot_shares_read_only_position_without_history() {
        let mut source = Generated::default();
        let page = initial(&mut source).await;
        let pager = page.pager.queue_snapshot();
        assert_eq!(pager.retained_checkpoints(), 0);
        assert!(std::ptr::eq(
            page.pager.next.pages.front().unwrap().tracks.as_ptr(),
            pager.next.pages.front().unwrap().tracks.as_ptr(),
        ));
        let mut queue = Window { pager, ..initial(&mut source).await };
        for offset in (20..=80).step_by(20) {
            queue = step(&mut source, &queue, offset).await.ok().unwrap();
        }
        let next = step(&mut source, &page, 20).await.ok().unwrap();
        assert_ne!(next.rows[0].uri, queue.rows[0].uri);
        let back = step(&mut source, &next, 0).await.ok().unwrap();
        assert_eq!(back.rows[0].uri, page.rows[0].uri);
        assert_eq!(source.root_requests, 2);
    }
}
