use super::*;
fn uri(n:u64)->String{format!("spotify:track:{n:022}")}
fn live()->Playback{Playback{generation:10,phase:Phase::Playing,failed:false,sink_running:true,load_pending:false,control_pending:false}}
fn stopped()->Playback{Playback{phase:Phase::Stopped,sink_running:false,..live()}}
fn completed()->Completion{Completion{generation:10,exhausted:true,terminal:true,failed:false,sink_ack:true,helper_ack:true,samples:100}}
fn queue(more:bool)->Queue{Queue::new(1,Kind::Playlist,vec![uri(1),uri(2)],0,more,10).unwrap()}
#[test]
fn spotify_queue_manual_next_reserves_but_does_not_commit(){let mut q=queue(false);let t=q.manual(Direction::Next,live()).unwrap();assert!(t.stop_required);assert_eq!(q.current(),uri(1));assert_eq!(q.target(t).unwrap(),Some(uri(2).as_str()));q.started(t,11).unwrap();assert_eq!(q.current(),uri(2));}
#[test]
fn spotify_queue_manual_previous_preserves_duplicate_occurrences(){let mut q=Queue::new(1,Kind::Album,vec![uri(1),uri(1)],0,false,10).unwrap();let t=q.manual(Direction::Next,live()).unwrap();q.started(t,11).unwrap();let t=q.manual(Direction::Previous,Playback{generation:11,..live()}).unwrap();q.started(t,12).unwrap();assert!(!q.view().can_previous);assert!(q.view().can_next);}
#[test]
fn spotify_queue_completion_requires_every_native_proof(){for absent in 0..8{let mut q=queue(false);let mut p=stopped();let mut c=completed();match absent{0=>c.generation=9,1=>c.exhausted=false,2=>c.terminal=false,3=>c.failed=true,4=>c.sink_ack=false,5=>c.helper_ack=false,6=>c.samples=0,_=>p.sink_running=true};assert!(q.natural(p,c).is_err());assert!(!q.view().pending);}}
#[test]
fn spotify_queue_ended_is_not_qualified_stopped(){let mut q=queue(false);assert!(q.natural(Playback{phase:Phase::Ended,..stopped()},completed()).is_err());let t=q.natural(stopped(),completed()).unwrap();assert!(!t.stop_required);assert!(q.natural(stopped(),completed()).is_err());}
#[test]
fn spotify_queue_failure_never_retries(){let mut q=queue(false);let t=q.natural(stopped(),completed()).unwrap();q.fail(t).unwrap();assert!(q.natural(stopped(),completed()).is_err());assert!(q.manual(Direction::Next,stopped()).is_err());assert!(!q.view().auto_enabled);}
#[test]
fn spotify_queue_stop_disarms_natural_but_explicit_next_works(){let mut q=queue(false);q.disarm();assert!(q.natural(stopped(),completed()).is_err());assert!(q.manual(Direction::Next,stopped()).is_ok());}
#[test]
fn spotify_queue_stale_generation_and_control_pending_refuse(){for p in [Playback{generation:9,..live()},Playback{control_pending:true,..live()},Playback{load_pending:true,..live()},Playback{failed:true,..live()}]{let mut q=queue(false);assert!(q.manual(Direction::Next,p).is_err());assert!(!q.view().pending);}}
#[test]
fn spotify_queue_old_epoch_and_consumed_tickets_cannot_commit(){let mut q=queue(false);let t=q.manual(Direction::Next,live()).unwrap();let mut replacement=Queue::new(2,Kind::Album,vec![uri(3),uri(4)],0,false,10).unwrap();assert!(replacement.started(t,11).is_err());q.disarm();assert!(q.started(t,11).is_err());}
#[test]
fn spotify_queue_page_bounds_and_empty_continuation_refuse(){let mut q=Queue::new(1,Kind::Liked,vec![uri(1)],0,true,10).unwrap();let t=q.manual(Direction::Next,stopped()).unwrap();assert_eq!(t.target,Target::FetchNext);assert!(q.provide(t,vec![],true).is_err());assert!(q.provide(t,(2..8).map(uri).collect(),true).is_err());q.provide(t,vec![],false).unwrap();assert!(q.provide(t,vec![],false).is_err());q.terminal(t).unwrap();assert!(!q.view().auto_enabled);}
#[test]
fn spotify_queue_previous_history_stays_at_most_thirty_two(){let mut q=Queue::new(1,Kind::Album,vec![uri(1)],0,true,10).unwrap();let mut generation=10;for n in 2..150{let t=q.manual(Direction::Next,Playback{generation,..stopped()}).unwrap();if t.target==Target::FetchNext{q.provide(t,vec![uri(n)],true).unwrap();}generation+=1;q.started(t,generation).unwrap();assert!(q.view().retained<=38);assert!(q.recent().len()<=32);}let mut previous=0;while let Ok(t)=q.manual(Direction::Previous,Playback{generation,..stopped()}){generation+=1;q.started(t,generation).unwrap();previous+=1;}assert_eq!(previous,32);}
#[test]
fn spotify_queue_browsing_does_not_exist_in_playback_identity(){let mut q=queue(false);let before=q.current().to_owned();let unrelated_catalog=vec![uri(7),uri(8)];assert_ne!(unrelated_catalog[0],before);let t=q.manual(Direction::Next,live()).unwrap();assert_eq!(q.target(t).unwrap(),Some(uri(2).as_str()));assert_eq!(q.view().epoch,1);}
#[test]
fn spotify_queue_explicit_failed_flag_preserves_position_and_fences_ticket(){let mut q=queue(false);let t=q.manual(Direction::Next,live()).unwrap();q.failed();assert_eq!(q.current(),uri(1));assert!(q.started(t,11).is_err());assert!(q.view().failed);}
