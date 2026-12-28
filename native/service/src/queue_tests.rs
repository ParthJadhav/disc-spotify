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
fn spotify_queue_failure_never_retries() {
    let mut q = queue(false);
    let ticket = q.natural(stopped(), completed()).unwrap();
    q.failed();
    assert_eq!(q.target(ticket), Err(Error::Stale));
    assert_eq!(q.natural(stopped(), completed()), Err(Error::Failed));
    assert_eq!(q.manual(Direction::Next, stopped()), Err(Error::Failed));
    assert!(!q.view().auto_enabled);
}
#[test]
fn spotify_queue_stop_disarms_natural_but_explicit_next_works(){let mut q=queue(false);q.disarm();assert!(q.natural(stopped(),completed()).is_err());assert!(q.manual(Direction::Next,stopped()).is_ok());}
#[test]
fn spotify_queue_stale_generation_and_control_pending_refuse(){for p in [Playback{generation:9,..live()},Playback{control_pending:true,..live()},Playback{load_pending:true,..live()},Playback{failed:true,..live()}]{let mut q=queue(false);assert!(q.manual(Direction::Next,p).is_err());assert!(!q.view().pending);}}
#[test]
fn spotify_queue_old_epoch_and_consumed_tickets_cannot_commit(){let mut q=queue(false);let t=q.manual(Direction::Next,live()).unwrap();let mut replacement=Queue::new(2,Kind::Album,vec![uri(3),uri(4)],0,false,10).unwrap();assert!(replacement.started(t,11).is_err());q.disarm();assert!(q.started(t,11).is_err());}
#[test]
fn spotify_queue_page_bounds_and_empty_continuation_refuse(){let mut q=Queue::new(1,Kind::Liked,vec![uri(1)],0,true,10).unwrap();let t=q.manual(Direction::Next,stopped()).unwrap();assert_eq!(t.target,Target::FetchNext);assert!(q.provide(t,vec![],true).is_err());assert!(q.provide(t,(2..=22).map(uri).collect(),true).is_err());q.provide(t,vec![],false).unwrap();assert!(q.provide(t,vec![],false).is_err());q.terminal(t).unwrap();assert!(!q.view().auto_enabled);}
#[test]
fn spotify_queue_previous_history_stays_at_most_thirty_two(){let mut q=Queue::new(1,Kind::Album,vec![uri(1)],0,true,10).unwrap();let mut generation=10;for n in 2..150{let t=q.manual(Direction::Next,Playback{generation,..stopped()}).unwrap();if t.target==Target::FetchNext{q.provide(t,vec![uri(n)],true).unwrap();}generation+=1;q.started(t,generation).unwrap();assert!(q.view().retained<=53);assert!(q.recent().len()<=32);}let mut previous=0;while let Ok(t)=q.manual(Direction::Previous,Playback{generation,..stopped()}){generation+=1;q.started(t,generation).unwrap();previous+=1;}assert_eq!(previous,32);}
#[test]
fn spotify_queue_browsing_does_not_exist_in_playback_identity(){let mut q=queue(false);let before=q.current().to_owned();let unrelated_catalog=vec![uri(7),uri(8)];assert_ne!(unrelated_catalog[0],before);let t=q.manual(Direction::Next,live()).unwrap();assert_eq!(q.target(t).unwrap(),Some(uri(2).as_str()));assert_eq!(q.view().epoch,1);}
#[test]
fn spotify_queue_explicit_failed_flag_preserves_position_and_fences_ticket(){let mut q=queue(false);let t=q.manual(Direction::Next,live()).unwrap();q.failed();assert_eq!(q.current(),uri(1));assert!(q.started(t,11).is_err());assert!(q.view().failed);}
#[test]
fn spotify_queue_outage_boundary_makes_the_reserved_next_current_without_a_start(){
    let mut q=queue(false);let t=q.natural(stopped(),completed()).unwrap();
    let b=q.boundary(t).unwrap();assert_eq!(b.current(),uri(2));assert!(!b.view().pending&&b.view().auto_enabled&&!b.view().failed);
    assert_eq!(b.view().playback_generation,10);assert_eq!(q.current(),uri(1),"the live queue is untouched");
    // a replacement session's load rebinds it (restored), and progression continues from there
    let mut r=b.clone();assert!(r.restored(10).is_err());r.restored(12).unwrap();assert!(r.view().can_previous);
    // a failed live step leaves the snapshot intact
    q.failed();
    assert!(q.boundary(t).is_err());
    assert_eq!(b.current(), uri(2));
    // repeat-one replays the same occurrence
    let mut q=queue(false);q.settings(live(),None,Some(Repeat::Track)).unwrap();let t=q.natural(stopped(),completed()).unwrap();
    assert_eq!(t.target,Target::Replay);assert_eq!(q.boundary(t).unwrap().current(),uri(1));
    // a page fetch needs the provider; a manual Previous targets the previous occurrence
    let mut q=Queue::new(1,Kind::Liked,vec![uri(1)],0,true,10).unwrap();let t=q.natural(stopped(),completed()).unwrap();
    assert_eq!(t.target,Target::FetchNext);assert_eq!(q.boundary(t).err(),Some(Error::Unavailable));
    // ... once the page is provided, its first occurrence is the target
    q.provide(t,vec![uri(2),uri(3)],false).unwrap();assert_eq!(q.boundary(t).unwrap().current(),uri(2));
    let mut q=queue(false);let t=q.manual(Direction::Next,live()).unwrap();q.started(t,11).unwrap();
    let t=q.manual(Direction::Previous,Playback{generation:11,..live()}).unwrap();assert_eq!(q.boundary(t).unwrap().current(),uri(1));
    // a consumed ticket is stale
    let mut q=queue(false);let t=q.natural(stopped(),completed()).unwrap();q.started(t,11).unwrap();assert_eq!(q.boundary(t).err(),Some(Error::Stale));
}

#[test]
fn v8_shuffle_is_deterministic_reversible_and_does_not_move_current_or_history() {
    let make=||Queue::new(9,Kind::Album,(1..=20).map(uri).collect(),3,false,10).unwrap();
    let mut a=make();let mut b=make();
    a.settings(live(),Some(true),None).unwrap();b.settings(live(),Some(true),None).unwrap();
    assert_eq!(a.items,b.items);assert_eq!(a.current(),uri(4));assert_eq!(a.recent(),make().recent());
    assert_ne!(a.items,make().items);
    a.settings(live(),Some(false),None).unwrap();assert_eq!(a.items,make().items);
    a.settings(live(),Some(true),None).unwrap();let t=a.manual(Direction::Next,live()).unwrap();
    assert_eq!(a.settings(live(),Some(false),None),Err(Error::Busy));
    a.started(t,11).unwrap();let previous=a.manual(Direction::Previous,Playback{generation:11,..live()}).unwrap();
    assert_eq!(a.target(previous).unwrap(),Some(uri(4).as_str()));
}
#[test]
fn v8_repeat_track_only_replays_natural_qualified_end() {
    let mut q=queue(false);q.settings(live(),None,Some(Repeat::Track)).unwrap();
    let t=q.natural(stopped(),completed()).unwrap();assert_eq!(t.target,Target::Replay);
    assert_eq!(q.target(t).unwrap(),Some(uri(1).as_str()));q.started(t,11).unwrap();assert_eq!(q.current(),uri(1));
    let t=q.manual(Direction::Next,Playback{generation:11,..live()}).unwrap();
    assert_eq!(q.target(t).unwrap(),Some(uri(2).as_str()));
}
#[test]
fn v8_repeat_context_fetches_again_and_keeps_previous_across_wrap() {
    let mut q=Queue::new(3,Kind::Liked,vec![uri(1)],0,false,10).unwrap();
    q.settings(live(),None,Some(Repeat::Context)).unwrap();assert!(q.view().can_next);
    let t=q.natural(stopped(),completed()).unwrap();assert_eq!(t.target,Target::FetchNext);
    q.provide(t,vec![uri(1),uri(2)],false).unwrap();q.started(t,11).unwrap();
    assert_eq!(q.current(),uri(1));assert!(q.view().can_previous);
    let t=q.manual(Direction::Previous,Playback{generation:11,..live()}).unwrap();
    assert_eq!(q.target(t).unwrap(),Some(uri(1).as_str()));
    let mut radio=Queue::new(1,Kind::Radio,vec![uri(1)],0,true,10).unwrap();
    assert_eq!(radio.settings(live(),None,Some(Repeat::Context)),Err(Error::Unavailable));
}
#[test]
fn v8_queue_retains_at_most_history_current_and_one_window_under_shuffle() {
    let mut q=Queue::new(1,Kind::Liked,vec![uri(1)],0,true,10).unwrap();q.settings(live(),Some(true),None).unwrap();
    let mut generation=10;
    for batch in 0..10 {
        for _ in 0..20 {
            let t=q.manual(Direction::Next,Playback{generation,..stopped()}).unwrap();
            if t.target==Target::FetchNext {q.provide(t,(0..20).map(|n|uri(2+batch*20+n)).collect(),true).unwrap();}
            generation+=1;q.started(t,generation).unwrap();assert!(q.items.len()<=53);
            let positions: std::collections::HashSet<_> = q.items.iter().map(|(_, id)| *id).collect();
            assert_eq!(q.items.len(), positions.len());
        }
    }
}

#[test]
fn unavailable_skips_preserve_generation_and_consumed_completion_in_both_directions() {
    for direction in [Direction::Next, Direction::Previous] {
        let selected=if direction==Direction::Next {0}else{6};
        let mut q=Queue::new(1,Kind::Album,(1..=7).map(uri).collect(),selected,false,10).unwrap();
        let mut t=q.manual(direction,stopped()).unwrap();
        for _ in 0..4 {
            let old=t;
            t=q.skip_unavailable(t).unwrap();
            assert!(!t.stop_required);assert_eq!(q.view().playback_generation,10);
            assert!(q.started(old,11).is_err());
        }
        assert_eq!(q.target(t).unwrap(),Some(uri(if direction==Direction::Next{6}else{2}).as_str()));
        q.started(t,11).unwrap();assert_eq!(q.view().playback_generation,11);
        let back=q.manual(if direction==Direction::Next{Direction::Previous}else{Direction::Next},Playback{generation:11,..stopped()}).unwrap();
        assert_eq!(q.target(back).unwrap(),Some(uri(if direction==Direction::Next{1}else{7}).as_str()));
    }
    let mut q=Queue::new(1,Kind::Liked,(1..=4).map(uri).collect(),0,false,10).unwrap();
    let t=q.natural(stopped(),completed()).unwrap();
    let t=q.skip_unavailable(t).unwrap();
    assert_eq!(q.consumed_completion,Some(10));
    assert!(q.natural(stopped(),completed()).is_err());
    q.disarm();assert!(q.skip_unavailable(t).is_err());
}
#[test]
fn unavailable_first_provider_item_fetches_next_window_and_repeat_track_does_not_loop() {
    let mut q=Queue::new(1,Kind::Liked,vec![uri(1)],0,true,10).unwrap();
    let t=q.natural(stopped(),completed()).unwrap();
    q.provide(t,vec![uri(2)],true).unwrap();
    let t=q.skip_unavailable(t).unwrap();assert_eq!(t.target,Target::FetchNext);
    q.provide(t,vec![uri(3)],false).unwrap();q.started(t,11).unwrap();assert_eq!(q.current(),uri(3));
    let mut q=queue(false);q.settings(live(),None,Some(Repeat::Track)).unwrap();
    let t=q.natural(stopped(),completed()).unwrap();assert_eq!(t.target,Target::Replay);
    let t=q.skip_unavailable(t).unwrap();assert_eq!(t.target,Target::Cached);
    assert_eq!(q.target(t).unwrap(),Some(uri(2).as_str()));
    assert_eq!(q.skip_unavailable(t),Err(Error::Exhausted));assert!(!q.view().auto_enabled);
}

#[test]
fn queue_snapshot_shares_uris_and_keeps_occurrence_order_independent() {
    let original = Queue::new(9, Kind::Playlist, (1..=20).map(|i| uri(i % 7)).collect(), 3, false, 10).unwrap();
    let mut staged = original.clone();
    let pointers = |q: &Queue| q.retained().map(|s| s.as_ptr()).collect::<Vec<_>>();
    assert_eq!(pointers(&original), pointers(&staged));
    staged.settings(live(), Some(true), None).unwrap();
    let positions = |q: &Queue| q.items.iter().map(|(_, id)| *id).collect::<Vec<_>>();
    assert_eq!(positions(&staged), [0,1,2,3,17,8,6,7,4,13,9,19,12,11,15,5,16,18,14,10]);
    assert_eq!(staged.recent(), original.recent());
    let next = staged.manual(Direction::Next, live()).unwrap();
    assert_eq!(staged.target(next).unwrap(), Some(uri(4).as_str()));
    let new_ticket = staged.skip_unavailable(next).unwrap();
    staged.disarm();
    assert_eq!(staged.target(new_ticket), Err(Error::Stale));
    staged.settings(live(), Some(false), None).unwrap();
    let mut expected = pointers(&original);
    expected.remove(17);
    assert_eq!(pointers(&staged), expected);
    assert_eq!(positions(&staged), (0..20).filter(|id| *id != 17).collect::<Vec<_>>());
    assert_eq!(original.view().retained, 20);
}
