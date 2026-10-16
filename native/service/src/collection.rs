//! Single-current-item collection operations. No Web API token/scopes or retries.
use super::*;
use librespot_protocol::collection2v2::{CollectionItem,ContainsRequest,ContainsResponse,WriteRequest};
use std::time::{SystemTime,UNIX_EPOCH};

fn body(username:&str,uri:&str,saved:Option<bool>,now:u64)->Result<Vec<u8>> {
    if !account::valid_native_username(username) {return Err(fail("collection_invalid",3));}
    identity(uri,"collection_invalid")?;
    let item=CollectionItem{uri:uri.into(),is_removed:saved==Some(false),
        added_at:if saved==Some(true) {now.try_into().map_err(|_|fail("collection_invalid",8))?}else{0},..Default::default()};
    if saved.is_some() {
        WriteRequest{username:username.into(),set:"collection".into(),items:vec![item],..Default::default()}.write_to_bytes()
    } else {
        ContainsRequest{username:username.into(),set:"collection".into(),items:vec![item],..Default::default()}.write_to_bytes()
    }.map_err(|_|fail("collection_invalid",3))
}
fn found(body:&[u8])->Result<bool> {
    if body.len()>1024{return Err(fail("collection_unavailable",8));}
    let value=ContainsResponse::parse_from_bytes(body).map_err(|_|fail("collection_unavailable",3))?;
    if value.found.len()!=1{return Err(fail("collection_unavailable",9));}
    Ok(value.found[0])
}
async fn operation(session:&Session,uri:&str,saved:Option<bool>)->Result<Option<bool>> {
    let username=Zeroizing::new(session.username());
    if session.is_invalid(){return Err(fail("collection_unavailable",9));}
    let now=SystemTime::now().duration_since(UNIX_EPOCH).map_err(|_|fail("collection_invalid",9))?.as_secs();
    let body=body(&username,uri,saved,now)?;
    let raw=session.spclient().base_url().await.map_err(|e|Failure::core("collection_unavailable",e))?;
    let mut url=base(&raw,"collection_unavailable")?;
    url.set_path(if saved.is_some(){"/collection/v2/write"}else{"/collection/v2/contains"});
    let mut attempted=false;let mut status=0;
    let result=request_media(session,url,Some(body),RequestMedia::Collection,"collection_unavailable",&mut attempted,&mut status).await;
    if status==401||status==403{return Err(fail("collection_forbidden",7));}
    let bytes=result?;
    if session.is_invalid()||session.username()!=username.as_str(){return Err(fail("collection_unavailable",9));}
    if saved.is_some(){Ok(None)}else{found(&bytes).map(Some)}
}
pub async fn contains(session:&Session,uri:&str,cancel:&mut Cancellation)->Result<bool> {
    bounded("collection_unavailable",5,async {operation(session,uri,None).await?.ok_or_else(||fail("collection_unavailable",9))},cancel).await
}
pub async fn save(session:&Session,uri:&str,saved:bool,cancel:&mut Cancellation)->Result<()> {
    bounded("collection_unavailable",10,async {
        operation(session,uri,Some(saved)).await?;
        if operation(session,uri,None).await?!=Some(saved){return Err(fail("collection_unconfirmed",9));}
        Ok(())
    },cancel).await
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn v8_collection_add_remove_and_contains_are_single_current_track() {
        let uri="spotify:track:0000000000000000000001";
        for saved in [true,false] {
            let parsed=WriteRequest::parse_from_bytes(&body("synthetic",uri,Some(saved),100).ok().unwrap()).unwrap();
            assert_eq!(parsed.username,"synthetic");assert_eq!(parsed.set,"collection");assert_eq!(parsed.items.len(),1);
            assert_eq!(parsed.items[0].uri,uri);assert_eq!(parsed.items[0].is_removed,!saved);
            assert_eq!(parsed.items[0].added_at,if saved{100}else{0});
        }
        let parsed=ContainsRequest::parse_from_bytes(&body("synthetic",uri,None,100).ok().unwrap()).unwrap();
        assert_eq!(parsed.items.len(),1);assert_eq!(parsed.items[0].uri,uri);
        assert!(body("synthetic","spotify:track:bad",Some(true),100).is_err());
        assert!(body("synthetic",uri,Some(true),u64::MAX).is_err());
    }
    #[test]
    fn v8_collection_contains_is_exactly_one_boolean() {
        for saved in [true,false] {assert_eq!(found(&ContainsResponse{found:vec![saved],..Default::default()}.write_to_bytes().unwrap()).ok(),Some(saved));}
        assert!(found(&[]).is_err());assert!(found(&[0xff]).is_err());
        assert!(found(&ContainsResponse{found:vec![true,false],..Default::default()}.write_to_bytes().unwrap()).is_err());
        assert!(found(&vec![0;1025]).is_err());
    }
}
