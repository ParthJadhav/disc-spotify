//! Current-track-only, bounded native lyrics. No disk cache and no retries.
use super::{base, identity, request_media, RequestMedia};
use librespot_core::Session;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::time::Duration;

pub const WINDOW: usize = 40;
pub const TEXT_BYTES: usize = 200;
const MAX_LINES: usize = 512;
#[derive(Clone, Serialize)]
pub struct Line { pub start_ms: Option<u64>, pub text: String }
#[derive(Clone, Serialize)]
pub struct Colors { pub background: u32, pub text: u32, pub highlight: u32 }
pub struct Data {
    pub state: &'static str, sync: &'static str, lines: Vec<Line>,
    provider: String, colors: Option<Colors>, rtl: bool,
}
impl Data {
    fn state(state: &'static str) -> Self {
        Self {state,sync:"none",lines:vec![],provider:String::new(),colors:None,rtl:false}
    }
    pub fn window(&self, instance: &str, generation: u64, offset: usize) -> Value {
        let lines=self.lines.iter().skip(offset).take(WINDOW).collect::<Vec<_>>();
        json!({"instance_id":instance,"generation":generation,"state":self.state,
            "sync":self.sync,"offset":offset,"total":self.lines.len(),
            "has_more":offset.saturating_add(lines.len())<self.lines.len(),"lines":lines,
            "provider":self.provider,"colors":self.colors,"rtl":self.rtl})
    }
}
fn truncate(mut value: String, cap: usize) -> String {
    let mut end=value.len().min(cap);while !value.is_char_boundary(end) {end-=1;}
    value.truncate(end);value
}
#[derive(Deserialize)]
struct Envelope { lyrics: Raw, colors: Option<RawColors> }
#[derive(Deserialize)]
#[serde(rename_all="camelCase")]
struct Raw {
    sync_type:String, lines:Vec<RawLine>,
    #[serde(default)] provider:String,
    #[serde(default)] provider_display_name:String,
    #[serde(default)] is_rtl_language:bool,
}
#[derive(Deserialize)]
#[serde(rename_all="camelCase")]
struct RawLine { #[serde(default)] start_time_ms:String, words:String }
#[derive(Deserialize)]
#[serde(rename_all="camelCase")]
struct RawColors { background:i32, text:i32, highlight_text:i32 }
fn timestamp(raw:&str)->Option<u64> {
    if raw.is_empty()||raw.len()>10||!raw.bytes().all(|b|b.is_ascii_digit()) {return None;}
    raw.parse::<u64>().ok().filter(|ms|*ms<=86_400_000)
}
fn parse(body:&[u8])->Data {
    if body.len()>64*1024 {return Data::state("error");}
    let Ok(raw)=serde_json::from_slice::<Envelope>(body) else {return Data::state("error");};
    let sync=match raw.lyrics.sync_type.as_str() {"LINE_SYNCED"=>"line","UNSYNCED"=>"none",_=>return Data::state("error")};
    if raw.lyrics.lines.len()>MAX_LINES {return Data::state("error");}
    let provider=if raw.lyrics.provider_display_name.is_empty(){raw.lyrics.provider}else{raw.lyrics.provider_display_name};
    // Attribution is preserved in full or the payload is refused, never silently clipped.
    if provider.len()>200 || provider.chars().any(char::is_control) {return Data::state("error");}
    let mut previous=0;let mut lines=Vec::new();
    for line in raw.lyrics.lines {
        let start=if sync=="line" {
            let Some(ms)=timestamp(&line.start_time_ms) else {return Data::state("error");};
            if ms<previous{return Data::state("error");}previous=ms;Some(ms)
        }else{None};
        if line.words.contains('\0') {return Data::state("error");}
        lines.push(Line {start_ms:start,text:truncate(line.words.chars().map(|c|if c.is_control(){' '}else{c}).collect(),TEXT_BYTES)});
    }
    if lines.iter().all(|line|line.text.trim().is_empty()) {return Data::state("unavailable");}
    Data {state:"available",sync,lines,provider,rtl:raw.lyrics.is_rtl_language,
        colors:raw.colors.map(|c|Colors {background:c.background as u32&0xffffff,text:c.text as u32&0xffffff,highlight:c.highlight_text as u32&0xffffff})}
}
fn http_state(status:u16)->&'static str {match status {204|404=>"unavailable",401|403=>"forbidden",_=>"error"}}
async fn fetch(session:&Session,uri:&str)->Data {
    let mut status=0;let mut attempted=false;
    let result=async {
        let raw=session.spclient().base_url().await.map_err(|_|())?;
        let mut url=base(&raw,"lyrics").map_err(|_|())?;
        let id=identity(uri,"lyrics").map_err(|_|())?.to_base62().map_err(|_|())?;
        url.set_path(&format!("/color-lyrics/v2/track/{id}"));
        url.query_pairs_mut().append_pair("product","0").append_pair("country",&session.country()).append_pair("salt",&rand::rng().next_u32().to_string());
        request_media(session,url,None,RequestMedia::Json,"lyrics",&mut attempted,&mut status).await.map_err(|_|())
    }.await;
    if session.is_invalid(){return Data::state("error");}
    match result {Ok(body)=>parse(&body),Err(())=>Data::state(http_state(status))}
}
/// A single task, aborted on track/session retirement. Polling never starts another fetch.
#[derive(Default)]
pub struct Engine {
    uri:String, data:Option<Data>, task:Option<tokio::task::JoinHandle<()>>,
    reply:Option<tokio::sync::oneshot::Receiver<Data>>,
}
impl Drop for Engine {fn drop(&mut self){if let Some(task)=self.task.take(){task.abort();}}}
impl Engine {
    pub fn reset(&mut self){*self=Self::default();}
    pub fn retain(&mut self,uri:Option<&str>){if uri!=Some(self.uri.as_str()){self.reset();}}
    pub fn read(&mut self,session:Session,uri:&str,instance:&str,generation:u64,offset:usize)->Value {
        self.retain(Some(uri));
        if self.uri.is_empty() {
            self.uri=uri.into();let (tx,rx)=tokio::sync::oneshot::channel();
            self.reply=Some(rx);
            let uri=uri.to_owned();
            self.task=Some(tokio::spawn(async move {
                let data=tokio::time::timeout(Duration::from_secs(10),fetch(&session,&uri)).await.unwrap_or_else(|_|Data::state("error"));
                let _=tx.send(data);
            }));
        }
        if let Some(rx)=&mut self.reply {
            match rx.try_recv(){Ok(data)=>{self.data=Some(data);self.reply=None;self.task=None;},
                Err(tokio::sync::oneshot::error::TryRecvError::Closed)=>{self.data=Some(Data::state("error"));self.reply=None;self.task=None;},_=>{}}
        }
        self.data.as_ref().unwrap_or(&Data::state("loading")).window(instance,generation,offset)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn fixture(sync:&str,lines:Value)->Vec<u8>{serde_json::to_vec(&json!({"lyrics":{"syncType":sync,"providerDisplayName":"Musixmatch","isRtlLanguage":true,"lines":lines},"colors":{"background":-1,"text":-16777216,"highlightText":-65536}})).unwrap()}
    #[test] fn synced_unsynced_rtl_and_attribution() {
        let body=fixture("LINE_SYNCED",json!([{"startTimeMs":"0","words":"مرحبا"},{"startTimeMs":"1000","words":""}]));
        let d=parse(&body);assert_eq!(d.state,"available");let w=d.window("i",3,0);
        assert_eq!(w["provider"],"Musixmatch");assert_eq!(w["rtl"],true);assert_eq!(w["colors"]["background"],0xffffff);
        assert_eq!(w["lines"][0]["text"],"مرحبا");assert_eq!(w["lines"][1]["start_ms"],1000);
        let d=parse(&fixture("UNSYNCED",json!([{"words":"plain"}])));assert_eq!(d.window("i",1,0)["lines"][0]["start_ms"],Value::Null);
    }
    #[test] fn bounds_and_malformed_are_errors_not_absence() {
        for body in [b"{}".to_vec(),b"bad".to_vec(),vec![b' ';65537],fixture("WORD_SYNCED",json!([])),
            fixture("LINE_SYNCED",json!([{"startTimeMs":"2","words":"a"},{"startTimeMs":"1","words":"b"}]))] {
            assert_eq!(parse(&body).state,"error");
        }
        assert_eq!(parse(&fixture("UNSYNCED",json!([]))).state,"unavailable");
        assert_eq!(parse(&fixture("UNSYNCED",json!(vec![json!({"words":"a"});513]))).state,"error");
        // Controls are normalized before truncation; quotes/backslashes expand at most 2x.
        // The 64KiB input with six-byte escapes still produces a bounded display window.
        let d=parse(&fixture("UNSYNCED",json!(vec![json!({"words":"x\u{1}".repeat(100)});41])));
        assert_eq!(d.state,"available");let w=d.window("i",1,0);assert_eq!(w["lines"].as_array().unwrap().len(),40);
        assert_eq!(w["has_more"],true);assert!(serde_json::to_vec(&w).unwrap().len()<32768);
        let d=parse(&fixture("UNSYNCED",json!([{"words":"界".repeat(100)}])));assert_eq!(d.lines[0].text.len(),198);
        assert_eq!(http_state(404),"unavailable");assert_eq!(http_state(403),"forbidden");assert_eq!(http_state(429),"error");
    }
    #[tokio::test] async fn current_only_cache_and_cancel() {
        let mut e=Engine::default();e.uri="one".into();e.data=Some(Data::state("unavailable"));
        e.retain(Some("one"));assert!(e.data.is_some());e.retain(Some("two"));assert!(e.data.is_none());
        let task=tokio::spawn(std::future::pending::<()>());let abort=task.abort_handle();e.task=Some(task);e.reset();
        tokio::task::yield_now().await;assert!(abort.is_finished());
    }
}
