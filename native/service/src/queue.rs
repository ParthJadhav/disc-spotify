//! Pure bounded queue ownership. Does not fetch, play, stop, or log private URIs.
//! The actor remains the sole owner of native Player and provider cursors.
use std::{collections::VecDeque, sync::Arc};
const HISTORY:usize=32;
const PAGE:usize=crate::catalog::ROWS;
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
pub enum Target {Cached,FetchNext,Replay,End}
#[derive(Clone,Copy,Debug,PartialEq,Eq,serde::Deserialize,serde::Serialize)]
#[serde(rename_all="snake_case")]
pub enum Repeat {Off,Context,Track}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct Ticket {epoch:u64,serial:u64,direction:Direction,pub target:Target,pub stop_required:bool}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct View {
    pub epoch:u64,pub kind:Kind,pub playback_generation:u64,pub pending:bool,
    pub auto_enabled:bool,pub failed:bool,pub can_previous:bool,pub can_next:bool,
    pub retained:usize,pub shuffle:bool,pub repeat:Repeat,
}
// No Debug/Serialize: URIs stay in private actor memory, never diagnostic text.
#[derive(Clone)]
pub struct Queue {
    epoch:u64,kind:Kind,index:usize,more:bool,
    // Share immutable track IDs across staged and recovery copies. Always move
    // an occurrence's provider position with it, even for repeated tracks.
    items: VecDeque<(Arc<str>, u64)>,
    generation:u64,serial:u64,pending:Option<Ticket>,armed:bool,failed:bool,
    consumed_completion:Option<u64>,page_provided:bool,
    shuffle:bool,repeat:Repeat,next_order:u64,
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
        let next_order=items.len() as u64;
        Ok(Self{epoch,kind,next_order,shuffle:false,repeat:Repeat::Off,
            items:items.into_iter().map(Arc::from).zip(0..next_order).collect(),index:selected,more,generation,serial:0,
            pending:None,armed:true,failed:false,consumed_completion:None,page_provided:false})
    }
    // Rebind only the private retained queue after a positively joined old owner.
    pub fn restored(&mut self,generation:u64) -> Result<(),Error> {
        if generation<=self.generation || self.pending.is_some() || self.failed {return Err(Error::Stale);}
        self.generation=generation;self.consumed_completion=None;Ok(())
    }
    pub fn serial(&self)->u64 {self.serial}
    pub fn current(&self)->&str {&self.items[self.index].0}
    pub fn retained(&self)->impl Iterator<Item=&str> {self.items.iter().map(|(uri, _)| uri.as_ref())}
    pub fn recent(&self)->Vec<String> {self.items.iter().take(self.index+1).rev().take(HISTORY).rev().map(|(uri, _)| uri.to_string()).collect()}
    pub fn radio(&mut self) {self.kind=Kind::Radio;}
    pub fn failed(&mut self) {self.pending=None;self.armed=false;self.failed=true;}
    pub fn view(&self)->View {
        View{epoch:self.epoch,kind:self.kind,playback_generation:self.generation,pending:self.pending.is_some(),
            auto_enabled:self.armed,failed:self.failed,can_previous:self.index>0,
            can_next:self.index+1<self.items.len()||self.more||self.repeat==Repeat::Context,retained:self.items.len(),shuffle:self.shuffle,repeat:self.repeat}
    }
    pub fn settings(&mut self,playback:Playback,shuffle:Option<bool>,repeat:Option<Repeat>)->Result<(),Error> {
        self.healthy(playback)?;
        self.serial=self.serial.checked_add(1).ok_or(Error::Overflow)?;
        if let Some(on)=shuffle {self.shuffle=on;self.reorder();}
        if let Some(mode)=repeat {
            // Radio has no finite context to wrap; track repeat remains meaningful.
            if mode==Repeat::Context && self.kind==Kind::Radio {return Err(Error::Unavailable);}
            self.repeat=mode;
        }
        Ok(())
    }
    fn reorder(&mut self) {
        // Bounded window shuffle: current and played history never move. Stable occurrence IDs
        // restore provider order on Off, including duplicate URIs. No whole-library allocation.
        let epoch = self.epoch;
        let rank = |id: u64| {
            let mut x = id.wrapping_add(epoch.wrapping_mul(0x9e3779b97f4a7c15));
            x = (x ^ (x >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
            x = (x ^ (x >> 27)).wrapping_mul(0x94d049bb133111eb);
            x ^ (x >> 31)
        };
        let tail = &mut self.items.make_contiguous()[self.index+1..];
        // The occurrence ID breaks ties, so an in-place sort gives the same order.
        tail.sort_unstable_by_key(|(_, id)| if self.shuffle { (rank(*id), *id) } else { (*id, *id) });
    }
    pub fn healthy(&self,playback:Playback)->Result<(),Error> {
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
            Direction::Next if self.more||self.repeat==Repeat::Context=>Target::FetchNext,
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
        if self.repeat==Repeat::Track {
            self.serial=self.serial.checked_add(1).ok_or(Error::Overflow)?;
            let ticket=Ticket{epoch:self.epoch,serial:self.serial,direction:Direction::Next,target:Target::Replay,stop_required:false};
            self.pending=Some(ticket);return Ok(ticket);
        }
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
        let end=self.next_order.checked_add(items.len() as u64).ok_or(Error::Overflow)?;
        self.items.extend(items.into_iter().map(Arc::from).zip(self.next_order..end));
        self.next_order = end;
        self.more = more;
        self.page_provided = true;
        if self.shuffle { self.reorder(); }
        Ok(())
    }
    pub fn target(&self,ticket:Ticket)->Result<Option<&str>,Error> {
        if !self.matches(ticket) {return Err(Error::Stale);}
        if ticket.target==Target::Replay {return Ok(Some(self.current()));}
        let index=match ticket.direction {Direction::Next=>self.index+1,Direction::Previous=>self.index.checked_sub(1).ok_or(Error::Invalid)?};
        Ok(self.items.get(index).map(|(uri, _)| uri.as_ref()))
    }
    /// Call only after current native generation has actually started. Accepted
    /// commands alone do not advance queue position or certify output/audibility.
    pub fn started(&mut self,ticket:Ticket,generation:u64)->Result<(),Error> {
        if !self.matches(ticket)||generation<=self.generation {return Err(Error::Stale);}
        if self.target(ticket)?.is_none() {return Err(Error::Exhausted);}
        if ticket.target!=Target::Replay {self.index=match ticket.direction {Direction::Next=>self.index+1,Direction::Previous=>self.index-1};}
        while self.index>HISTORY {self.items.pop_front();self.index-=1;}
        self.generation=generation;self.pending=None;self.armed=true;Ok(())
    }
    /// Advance only a reserved, preflight-rejected occurrence. No load generation,
    /// samples, completion, or output acknowledgement is manufactured here.
    pub fn skip_unavailable(&mut self,ticket:Ticket)->Result<Ticket,Error> {
        if !self.matches(ticket) || self.target(ticket)?.is_none() {return Err(Error::Stale);}
        if ticket.target!=Target::Replay {
            // Remove the unavailable occurrence rather than making it played history.
            // Current remains the last actually started item until started() commits.
            let rejected=match ticket.direction {Direction::Next=>self.index+1,Direction::Previous=>self.index-1};
            self.items.remove(rejected);
            if ticket.direction==Direction::Previous {self.index-=1;}
        }
        self.pending=None;
        self.reserve(ticket.direction,false)
    }
    /// Session recovery only: a reserved step's target made current without a Player start, so a
    /// replacement session can load it from the beginning. A FetchNext target only once its page was provided.
    pub fn boundary(&self,ticket:Ticket)->Result<Self,Error> {
        if !self.matches(ticket) {return Err(Error::Stale);}
        let mut next=self.clone();
        match (ticket.target,ticket.direction) {
            (Target::Replay,_)=>{},
            (Target::Cached,Direction::Next) | (Target::FetchNext,Direction::Next)
                if self.index+1<self.items.len() && (ticket.target==Target::Cached||self.page_provided)=>{
                next.index+=1;
                while next.index>HISTORY {next.items.pop_front();next.index-=1;}
            },
            (Target::Cached,Direction::Previous) if self.index>0=>next.index-=1,
            _=>return Err(Error::Unavailable),
        }
        next.pending=None;next.armed=true;next.consumed_completion=None;Ok(next)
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
