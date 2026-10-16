//! Pure bounded queue ownership. Does not fetch, play, stop, or log private URIs.
//! The actor remains the sole owner of native Player and provider cursors.
use std::collections::VecDeque;
const HISTORY:usize=32;
const PAGE:usize=5;
const MAX_WINDOW:usize=HISTORY+1+PAGE;

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum Kind { Playlist,Album,Liked,Radio }
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum Direction {Next,Previous}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum Error {Invalid,Stale,Busy,Failed,Unavailable,Exhausted,Overflow}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum Phase {Idle,Loading,Playing,Paused,Stopped,Ended,Closed}
#[derive(Clone,Copy)]
pub struct Playback {
    pub generation:u64,pub phase:Phase,pub failed:bool,pub sink_running:bool,
    pub load_pending:bool,pub control_pending:bool,
}
#[derive(Clone,Copy)]
pub struct Completion {
    pub generation:u64,pub exhausted:bool,pub terminal:bool,pub failed:bool,
    pub sink_ack:bool,pub helper_ack:bool,pub samples:u64,
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum Target {Cached,FetchNext,End}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct Ticket {epoch:u64,serial:u64,direction:Direction,pub target:Target,pub stop_required:bool}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct View {
    pub epoch:u64,pub kind:Kind,pub playback_generation:u64,pub pending:bool,
    pub auto_enabled:bool,pub failed:bool,pub can_previous:bool,pub can_next:bool,
    pub retained:usize,
}
// No Debug/Serialize: URIs stay in private actor memory, never diagnostic text.
#[derive(Clone)]
pub struct Queue {
    epoch:u64,kind:Kind,items:VecDeque<String>,index:usize,more:bool,
    generation:u64,serial:u64,pending:Option<Ticket>,armed:bool,failed:bool,
    consumed_completion:Option<u64>,page_provided:bool,
}
fn valid_uri(uri:&str)->bool {
    uri.len()==36 && uri.starts_with("spotify:track:")
        && uri[14..].bytes().all(|b|b.is_ascii_alphanumeric())
}
impl Queue {
    /// Snapshot a validated visible context page after its chosen track starts.
    /// Search supplies ONLY the selected seed, never adjacent search results.
    pub fn new(epoch:u64,kind:Kind,items:Vec<String>,selected:usize,more:bool,generation:u64)->Result<Self,Error> {
        if epoch==0 || generation==0 || items.is_empty() || items.len()>PAGE
            || selected>=items.len() || items.iter().any(|s|!valid_uri(s)) {return Err(Error::Invalid);}
        Ok(Self{epoch,kind,items:items.into(),index:selected,more,generation,serial:0,
            pending:None,armed:true,failed:false,consumed_completion:None,page_provided:false})
    }
    pub fn current(&self)->&str {&self.items[self.index]}
    pub fn retained(&self)->impl Iterator<Item=&str> {self.items.iter().map(String::as_str)}
    pub fn recent(&self)->Vec<String> {self.items.iter().take(self.index+1).rev().take(HISTORY).rev().cloned().collect()}
    pub fn radio(&mut self) {self.kind=Kind::Radio;}
    pub fn failed(&mut self) {self.pending=None;self.armed=false;self.failed=true;}
    pub fn view(&self)->View {
        View{epoch:self.epoch,kind:self.kind,playback_generation:self.generation,pending:self.pending.is_some(),
            auto_enabled:self.armed,failed:self.failed,can_previous:self.index>0,
            can_next:self.index+1<self.items.len()||self.more,retained:self.items.len()}
    }
    fn healthy(&self,playback:Playback)->Result<(),Error> {
        if playback.generation!=self.generation {return Err(Error::Stale);}
        if self.failed||playback.failed {return Err(Error::Failed);}
        if self.pending.is_some()||playback.load_pending||playback.control_pending {return Err(Error::Busy);}
        if !matches!(playback.phase,Phase::Playing|Phase::Paused|Phase::Stopped) {return Err(Error::Unavailable);}
        Ok(())
    }
    fn reserve(&mut self,direction:Direction,stop_required:bool)->Result<Ticket,Error> {
        let target=match direction {
            Direction::Previous if self.index>0=>Target::Cached,
            Direction::Previous=>return Err(Error::Exhausted),
            Direction::Next if self.index+1<self.items.len()=>Target::Cached,
            Direction::Next if self.more=>Target::FetchNext,
            Direction::Next=>Target::End,
        };
        if target==Target::End {self.armed=false;return Err(Error::Exhausted);}
        self.serial=self.serial.checked_add(1).ok_or(Error::Overflow)?;
        let ticket=Ticket{epoch:self.epoch,serial:self.serial,direction,target,stop_required};
        self.pending=Some(ticket);self.page_provided=false;Ok(ticket)
    }
    /// This only reserves work. Actor must positively Stop before loading a new
    /// item if stop_required; no command/ACK is fabricated by the queue model.
    pub fn manual(&mut self,direction:Direction,playback:Playback)->Result<Ticket,Error> {
        self.healthy(playback)?;
        self.reserve(direction,playback.phase!=Phase::Stopped||playback.sink_running)
    }
    /// Called from the native actor's completion observation, independent of UI.
    /// Reserve once BEFORE any fetch/load; failure must never spin/retry itself.
    pub fn natural(&mut self,playback:Playback,completion:Completion)->Result<Ticket,Error> {
        self.healthy(playback)?;
        if !self.armed || self.consumed_completion==Some(playback.generation)
            || playback.phase!=Phase::Stopped || playback.sink_running
            || completion.generation!=playback.generation || completion.failed
            || !completion.exhausted || !completion.terminal || !completion.sink_ack
            || !completion.helper_ack || completion.samples==0 {return Err(Error::Unavailable);}
        self.consumed_completion=Some(playback.generation);
        self.reserve(Direction::Next,false)
    }
    fn matches(&self,ticket:Ticket)->bool {self.pending==Some(ticket)&&ticket.epoch==self.epoch}
    /// Page material and its cursor must be committed by the actor together.
    /// Every occurrence is retained, including repeated identical track URIs.
    pub fn provide(&mut self,ticket:Ticket,items:Vec<String>,more:bool)->Result<(),Error> {
        if !self.matches(ticket)||self.page_provided||ticket.target!=Target::FetchNext {return Err(Error::Stale);}
        if items.len()>PAGE || items.iter().any(|s|!valid_uri(s)) || (items.is_empty()&&more) {return Err(Error::Invalid);}
        if self.index+1!=self.items.len() {return Err(Error::Invalid);}
        while self.index>HISTORY {self.items.pop_front();self.index-=1;}
        if self.items.len()+items.len()>MAX_WINDOW {return Err(Error::Invalid);}
        self.items.extend(items);self.more=more;self.page_provided=true;Ok(())
    }
    pub fn target(&self,ticket:Ticket)->Result<Option<&str>,Error> {
        if !self.matches(ticket) {return Err(Error::Stale);}
        let index=match ticket.direction {Direction::Next=>self.index+1,Direction::Previous=>self.index.checked_sub(1).ok_or(Error::Invalid)?};
        Ok(self.items.get(index).map(String::as_str))
    }
    /// Call only after current native generation has actually started. Accepted
    /// commands alone do not advance queue position or certify output/audibility.
    pub fn started(&mut self,ticket:Ticket,generation:u64)->Result<(),Error> {
        if !self.matches(ticket)||generation<=self.generation {return Err(Error::Stale);}
        if self.target(ticket)?.is_none() {return Err(Error::Exhausted);}
        self.index=match ticket.direction {Direction::Next=>self.index+1,Direction::Previous=>self.index-1};
        while self.index>HISTORY {self.items.pop_front();self.index-=1;}
        self.generation=generation;self.pending=None;self.armed=true;Ok(())
    }
    pub fn terminal(&mut self,ticket:Ticket)->Result<(),Error> {
        if !self.matches(ticket)||self.target(ticket)?.is_some()||self.more {return Err(Error::Invalid);}
        self.pending=None;self.armed=false;Ok(())
    }
    pub fn fail(&mut self,ticket:Ticket)->Result<(),Error> {
        if !self.matches(ticket) {return Err(Error::Stale);}
        self.pending=None;self.armed=false;self.failed=true;Ok(())
    }
    /// Actor calls only when its Stop/Logout/cancellation intent has been
    /// consumed. This disarms progression; it does not claim resources stopped.
    pub fn disarm(&mut self) {self.pending=None;self.armed=false;}
}
#[cfg(test)]
#[path="queue_tests.rs"]
mod tests;
