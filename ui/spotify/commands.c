/* SPDX-License-Identifier: GPL-3.0-or-later */
/* Spotify screen part: commands: requests, replies, gestures, navigation.
 * Included by spotify_catalog.c (one translation unit: the parts share its statics and follow its order). */
/* ---------------- commands ---------------- */
/* native-state settling (busy, loading, pending) is followed fast only this long after the user's last request: a load
 * native never finishes must not keep ~16 round trips a second going while the screen is on */
#define SETTLE_WINDOW_MS 5000u
static uint64_t settle_until;
static void begin(cat_command command,const char *text,uint32_t offset,uint64_t generation,unsigned index) {
    /* hidden: the status loop and playback controls (Home, Quick Settings, local hand-off) only */
    if(!visible&&command!=CAT_STATUS&&command!=CAT_INFO&&command!=CAT_PAUSE&&command!=CAT_RESUME&&command!=CAT_STOP
       &&command!=CAT_QUEUE_STATUS&&command!=CAT_QUEUE_NEXT&&command!=CAT_QUEUE_PREVIOUS) return;
    if(command!=CAT_STATUS&&command!=CAT_QUEUE_STATUS&&command!=CAT_INFO&&command!=CAT_PAIRING&&command!=CAT_LYRICS)
        settle_until=sp_now_ms()+SETTLE_WINDOW_MS;
    /* a poll yields to anything; a catalog load to Stop and Logout; a pair-code fetch to Cancel */
    if(cat_busy(&client)) { if(poll_command(client.command)||((command==CAT_STOP||command==CAT_LOGOUT)&&catalog_request())
                               ||(command==CAT_CANCEL_AUTH&&client.command==CAT_PAIRING)) cat_cancel(&client); else return; }
    if(command==CAT_STATUS&&!client.native_pinned) command=CAT_INFO;
    uint64_t now=sp_now_ms();bool was_connecting=connecting();
    int started=(command==CAT_PAUSE||command==CAT_RESUME||command==CAT_STOP)?
        cat_begin_playback(&client,socket_path(),command,client.native_instance,generation,now):
        (command==CAT_AUTHORIZE||command==CAT_CANCEL_AUTH||command==CAT_PAIRING)?
        cat_begin_authorization(&client,socket_path(),command,client.native_instance,command==CAT_AUTHORIZE?0:client.state.authorization.id,now):
        command==CAT_SEARCH_CATEGORIES?cat_begin_search_categories(&client,socket_path(),client.native_instance,generation,text,now):
        command==CAT_LIBRARY_FILTER?cat_begin_library_filter(&client,socket_path(),client.native_instance,generation,filter_root_name(),text,now):
        library_command(command)?cat_begin_library(&client,socket_path(),command,client.native_instance,generation,index,now):
        (command==CAT_QUEUE_STATUS||command==CAT_QUEUE_NEXT||command==CAT_QUEUE_PREVIOUS)?
        cat_begin_queue(&client,socket_path(),command,client.native_instance,generation,now):
        command==CAT_LYRICS?cat_begin_lyrics(&client,socket_path(),client.native_instance,generation,offset,now):
        command==CAT_SEEK?cat_begin_seek(&client,socket_path(),client.native_instance,generation,offset,now):
        command==CAT_SAVE?cat_begin_save(&client,socket_path(),client.native_instance,generation,index!=0,now):
        command==CAT_SHUFFLE?cat_begin_shuffle(&client,socket_path(),client.native_instance,generation,index!=0,now):
        command==CAT_REPEAT?cat_begin_repeat(&client,socket_path(),client.native_instance,generation,(cat_repeat)index,now):
        command==CAT_RECOVERY_RETRY?cat_begin_recovery_retry(&client,socket_path(),client.native_instance,now):
        cat_begin(&client,socket_path(),command,text,offset,generation,index,now);
    if(started) {
        /* nothing reached the player service: a broken local link (catalog_unavailable...) starts or extends its failure;
         * a client-side fence (a stale identity, a refused query) asked nothing of the service and says nothing about it */
        bool link=trouble_link_code(client.error);
        if(link) trouble_link_failed(&link_trouble,client.error,now);
        bool releasing=rel.active&&command==CAT_STOP;   /* the hand-off's Stop: answered once, by spotify_release_begin */
        ownership_step(-1,now);release_cancel(LOCAL_RETRY);   /* no exchange happened: ambiguous */
        valid=false;control_wait=CAT_STATUS;clear_page();clear_code();code_fetched=false;cancel_switch(NULL);
        if(command==CAT_PAIRING) pair_failed(now);   /* the sign-in screen says so and retries by itself */
        restart_sent=false;
        if(command==CAT_LOGOUT) logout_pending=false;
        if(command==CAT_QUEUE_NEXT||command==CAT_QUEUE_PREVIOUS) queue_wait=CAT_STATUS;
        if(command==CAT_SHUFFLE||command==CAT_REPEAT||command==CAT_SAVE) setting_wait=CAT_STATUS;
        /* hidden, this was another screen's tap (Home, Quick Settings): its own -1 answers it, nothing waits */
        if(!poll_command(command)&&command!=CAT_PAIRING&&!releasing) sp_answer(!strcmp(client.error,"invalid_query")?"Use a shorter search":was_connecting?"Still connecting to Spotify..."
            :link?PRODUCT_NAME " isn't responding. Try again":"That changed. Try again");
    } else { sent_hidden=!visible;lv_timer_set_period(timer,20); }
    /* a read-only poll that went out changes nothing on the glass (its reply renders); anything else, or a failure, does */
    bool quiet=command==CAT_STATUS||command==CAT_QUEUE_STATUS||command==CAT_INFO||command==CAT_LYRICS;
    if(!quiet&&visible) notice_forget();   /* the user acted on SpotiDisc: an older notice is no longer the news */
    if(started||!valid||!quiet) render();
}
/* one next/previous, fenced by instance and the current playback generation; settled by native's own views */
static bool queue_send(cat_command command) {
    const cat_playback *p=&client.state.playback;
    queue_wait=command;queue_wait_generation=p->generation;queue_wait_deadline=sp_now_ms()+15000;
    begin(command,NULL,0,queue_wait_generation,0);
    if(!(cat_busy(&client)&&client.command==command)) { queue_wait=CAT_STATUS;render();return false; }
    return true;
}
/* settled: native moved to another generation, or shows nothing pending for the one we left, or failed */
static void queue_settle(uint64_t now) {
    if(queue_wait==CAT_STATUS||(cat_busy(&client)&&client.command==queue_wait)) return;
    const cat_queue *q=queue_view();const cat_playback *p=&client.state.playback;
    if(!valid||playback_failed()||now>=queue_wait_deadline) { queue_wait=CAT_STATUS;return; }
    if(!q||q->pending) return;
    /* moved on, or native answered the step authoritatively for the same generation: an error or no queue left */
    if((p->generation!=queue_wait_generation&&q->generation==p->generation)||q->error[0]||!strcmp(q->kind,"none")) queue_wait=CAT_STATUS;
}
/* The row this UI last selected, so a failed track can be retried from Now Playing with one tap. The song is found by its
 * URI in the window native holds now, never by a remembered row number: a list that was reloaded, paged or replaced may
 * have another song there. A retry is then the explicit row Select a list tap would send, on the current generation. */
static struct { bool set, filtered; list_root root; uint32_t offset; unsigned index; char uri[37], instance[33]; } last_pick;
/* the failed playback is the one that pick started (now_known), not a later queue item, on the same native */
static bool pick_failed(void) { return now_known&&last_pick.set&&last_pick.uri[0]&&!strcmp(last_pick.instance,client.native_instance); }
static int retry_index(void) {
    const cat_state *s=&client.state;
    if(!pick_failed()||!can_select()) return -1;
    if(last_pick.index<s->count&&!strcmp(last_pick.uri,s->tracks[last_pick.index].uri)) return (int)last_pick.index;   /* a playlist may hold it twice */
    for(unsigned i=0;i<s->count;i++) if(!strcmp(last_pick.uri,s->tracks[i].uri)) return (int)i;
    return -1;
}
/* The song is not in the current window, but it came from the top of Liked Songs, which can be asked for again: Try again
 * opens that list and selects the song once it is there (retry_step). Other lists cannot be reached in one request. */
static bool can_retry_reopen(void) {
    return pick_failed()&&last_pick.root==ROOT_LIKED&&!last_pick.filtered&&!last_pick.offset&&can_act();
}
static void open_list(list_root kind);
static struct { bool active; uint64_t serial, deadline; } retry_find;
static void retry_playing(lv_event_t *event) {
    if(!clicked(event)) return;
    int index=retry_index();
    if(index>=0) { select_row((unsigned)index);return; }
    if(!can_retry_reopen()) { spotify_catalog_back();return; }
    clear_page();control_generation=control_deadline=0;
    open_list(ROOT_LIKED);
    retry_find.active=true;retry_find.serial=list_serial;retry_find.deadline=sp_now_ms()+15000;
    begin(CAT_SAVED_TRACKS,NULL,0,0,0);render();
}
/* after each reply: the reopened list settled, so select the song in it, or leave the user on the list. Leaving the list,
 * opening another, or a failed load ends it: nothing starts later by itself. True while it waits or has just acted. */
static bool retry_step(void) {
    if(!retry_find.active) return false;
    bool here=view==VIEW_LIST&&sheet==SHEET_NONE&&list_serial==retry_find.serial&&pick_failed()&&playback_failed();
    if(!here||sp_now_ms()>=retry_find.deadline||(client.state.error[0]&&strcmp(client.state.error,"playback_failed"))) { retry_find.active=false;return false; }
    if(!can_act()||list_loading()||!page_current()||!family_ok()||client.state.offset) return true;   /* not its first window yet */
    retry_find.active=false;
    int index=retry_index();
    if(index>=0) select_row((unsigned)index); else sp_say("Couldn't find that song.\nPick another");
    return true;
}
static void start_select(unsigned index) {
    const cat_track *track=&client.state.tracks[index];
    last_pick.set=true;last_pick.root=root_kind;last_pick.filtered=filtering;last_pick.offset=client.state.offset;last_pick.index=index;
    snprintf(last_pick.uri,sizeof last_pick.uri,"%s",track->uri);snprintf(last_pick.instance,sizeof last_pick.instance,"%s",client.native_instance);
    release_cancel("Local play canceled");
    forget_now();
    snprintf(now_track,sizeof now_track,"%s",track->title[0]?track->title:"Untitled");
    snprintf(now_by,sizeof now_by,"%s",track->artist);
    snprintf(now_instance,sizeof now_instance,"%s",client.native_instance);
    now_before=client.state.playback.generation;now_known=true;
    begin(CAT_SELECT,NULL,0,client.state.generation,index);
    if(cat_busy(&client)&&client.command==CAT_SELECT) { playing_return=VIEW_LIST;view=VIEW_PLAYING;render(); }
    else forget_now();
}
/* After a reply: continue a pending switch only on a settled Stop (sink off, nothing pending) with
 * every fence intact; otherwise cancel. Returns true when the one Select should be sent now. */
static bool switch_step(cat_command command,int result,bool stop_settled) {
    if(!sw.active) return false;
    if(command==CAT_STOP) {
        if(result<0||!client.ok||!client.accepted) { cancel_switch("Couldn't switch tracks");return false; }
        sw.acked=true;
    } else if(result<0) { cancel_switch("Couldn't switch tracks");return false; }   /* no answer is never a go */
    if(!switch_fenced()) { cancel_switch(playback_failed()?NULL:"Track list changed. Tap the song again");return false; }
    if(!sw.acked) return false;
    if(stop_settled) return true;
    if(control_wait!=CAT_STOP) cancel_switch("Couldn't switch tracks");   /* the Stop ended some other way */
    return false;
}
static void library_action(cat_command command,unsigned index);
static bool back_step(void);
static void search_begin(void);
static void filter_begin(void);
/* once per opened list and native instance, only when the screen shows nothing for it and nothing is pending */
static void reload_once(void) {
    if(!nothing_loaded||view!=VIEW_LIST||sheet!=SHEET_NONE||sw.active||!can_act()||client.state.error[0]||list_refusal[0]
       ||(reloaded_serial==list_serial&&!strcmp(reloaded_instance,client.native_instance))) return;
    if(root_kind==ROOT_SEARCH&&!query[0]) return;
    reloaded_serial=list_serial;snprintf(reloaded_instance,sizeof reloaded_instance,"%s",client.native_instance);
    if(filtering) filter_begin();
    else if(root_kind==ROOT_LIKED) begin(CAT_SAVED_TRACKS,NULL,0,0,0);
    else if(root_kind==ROOT_SEARCH) search_begin();
    else library_action(root_kind==ROOT_ALBUMS?CAT_LIBRARY_ALBUMS:root_kind==ROOT_RECENT?CAT_LIBRARY_RECENT:CAT_LIBRARY_PLAYLISTS,0);
}
/* ---- the status cadence ----
 * Something the user started that native has not finished (a catalog load or search, a track loading, a control,
 * next/previous or setting still unconfirmed, a row switch, a local hand-off's Stop) is followed at POLL_SETTLE, so
 * its result shows within a frame or two instead of half a second later; then 500 ms on screen, and 5 s hidden,
 * signed out or with the panel off (spotify_catalog_screen_off). A reconnect is not a request: it waits at the normal pace. */
#define POLL_SETTLE 120u
static bool settling(void) {
    const cat_state *s=&client.state;const cat_playback *p=&s->playback;const cat_queue *q=queue_view();
    if(rel.active||control_wait!=CAT_STATUS||queue_wait!=CAT_STATUS) return true;   /* also hidden: Home, Quick Settings */
    if(!visible) return false;
    return setting_wait!=CAT_STATUS||sw.active||(cat_busy(&client)&&client.command==CAT_SELECT)
        ||(valid&&!s->reconnecting&&!recovering()&&sp_now_ms()<settle_until&&(s->busy||s->load_queued||p->load_pending||p->control_pending||!strcmp(p->phase,"loading")||(q&&q->pending)));
}
/* signed out with nothing under way (no sign-in, recovery or restore): the screen waits for a tap, native for nothing */
static bool signed_out_idle(void) {
    const cat_state *s=&client.state;const char *a=s->authorization.phase;
    return valid&&!s->grant_present&&!s->reconnecting&&!s->busy&&!recovering()&&!awaiting_code()&&strcmp(s->phase,"restoring")
        &&strcmp(a,"requesting_code")&&strcmp(a,"authenticating")&&strcmp(a,"saving")&&!logout_pending;
}
/* 500 ms only while the screen is on the glass with something to follow; hidden (Home and Quick Settings still read it,
 * their own controls settle fast), panel off or signed out, every 5 s; a pair code counting down, every second */
static uint32_t poll_interval(void) {
    /* Restart SpotiDisc in flight: look for the new service every second. A failure on the glass (FAILED, STUCK): check
     * every TROUBLE_RETRY_MS, the countdown it shows; a dead socket is never hammered at the settling pace. */
    if(restart_job.pid) return !visible||screen_off?5000u:1000u;   /* hidden or panel off: the battery's 5 s */
    if(!valid&&link_trouble.since) { trouble_stage st=service_stage(sp_now_ms());if(st==TROUBLE_FAILED||st==TROUBLE_STUCK) return TROUBLE_RETRY_MS; }
    if(settling()) return POLL_SETTLE;
    if(!visible||screen_off||signed_out_idle()) return 5000u;
    return awaiting_code()?1000u:500u;
}
/* the timer between requests: the poll cadence, or 100 ms while local playback is watched */
static uint32_t tick_period(void) {
    uint32_t period=poll_interval();
    /* a countdown or a restart's progress on the glass is redrawn each second; a restart is reaped each second */
    if(visible&&!screen_off&&(restart_job.pid||(!valid&&link_trouble.since))&&period>1000u) period=1000u;
    return rel.active||lp.active?(period<100u?period:100u):period;
}

static void tick(lv_timer_t *unused) {
    (void)unused;uint64_t now=sp_now_ms();
    /* Restart SpotiDisc: reaped here, never waited for; once it ends, look for the new service at once */
    if(trouble_restart_poll(&restart_job,now)) { last_poll=0;lv_timer_set_period(timer,tick_period());render(); }
    if(art_job.active) { art_collect();if(!art_job.active) render(); }
    if(rel.active&&now>=rel.deadline) { release_cancel(LOCAL_RETRY);render(); }   /* e.g. a queue that never disarms */
    if(control_wait!=CAT_STATUS&&now>=control_deadline) { control_wait=CAT_STATUS;valid=false;cancel_switch("Couldn't switch tracks");release_cancel(LOCAL_RETRY);render(); }
    local_pause_step(now);
    if(notice_until&&now>=notice_until) { notice_forget();render(); }   /* a notice's inline time is over: its line goes back to native's state */
    if(shown_code[0]&&now>=code_deadline) { clear_code();render(); }
    if(cat_busy(&client)) {
        bool was_recovering=recovering();
        cat_command command=client.command;
        /* what a queue read could change on the glass, to skip the render of an unchanged one */
        static cat_queue queue_before;bool was_valid=valid,was_rel=rel.active,was_owner=owner_seen,was_home=home_spotify,was_latch=queue_hold_latch;
        cat_command was_queue_wait=queue_wait,was_setting=setting_wait;
        if(command==CAT_QUEUE_STATUS) queue_before=client.queue;
        int result=cat_step(&client,now);if(!result) return;
        /* a parsed reply proves the link to the service, except INFO's: every failure unpins, so a native that answers
         * INFO but not STATUS (a version mismatch, S-14; a hung actor, S-12) would otherwise clear its own failure on
         * every cycle. Any failed exchange is a link failure (trouble.h). */
        if(result<0) trouble_link_failed(&link_trouble,client.error,now);
        else if(command!=CAT_INFO) { trouble_link_ok(&link_trouble);trouble_process_alive(&native_process,now); }
        /* v8.8: the detail INFO's process uptime says whether this is the process seen before, a respawn, or the one a
         * Restart SpotiDisc asked for (trouble_process_seen) */
        if(result>0&&command==CAT_INFO&&client.has_uptime) trouble_process_seen(&native_process,client.uptime_ms,now,restart_job.started);
        if(result<0) ownership_step(result,now);
        if(command==CAT_INFO) {
            if(result>0&&rel.active&&strcmp(rel.instance,client.native_instance)) release_cancel(LOCAL_RETRY);
            if(result>0&&strcmp(pinned_instance,client.native_instance)) {   /* a different native: no earlier failure applies */
                memset(art_failed,0,sizeof art_failed);art_failed_next=0;notice_forget();
                snprintf(pinned_instance,sizeof pinned_instance,"%s",client.native_instance);
                owned_serial=0;admission_pending=false;   /* nor does a window this list owned there (list_serial is never 0 in a list) */
            }
            if(result>0&&!client.queue_capable) queue_hold_latch=false;
            /* the code itself is fetched again; a failed fetch's backoff stays with its attempt (update_deadline drops it
             * once STATUS shows another attempt or instance) */
            valid=false;control_wait=queue_wait=CAT_STATUS;logout_pending=false;clear_page();clear_code();code_fetched=false;last_poll=now;
            if(result>0) restart_refused=false;   /* a (re)started native: Restart sign-in may work now */
            cancel_switch(NULL);render();
            if(result>0) begin(CAT_STATUS,NULL,0,0,0);else lv_timer_set_period(timer,tick_period());
            return;
        }
        if(command==CAT_QUEUE_STATUS) {   /* a read-only side view: never the catalog state, ownership verdict or a toast */
            if(result<0) valid=false;
            /* a successful view joins the retained verdict (armed progression is Spotify's audio); a failed read never clears it */
            else if(valid&&client.ok) { if(queue_view()) { queue_reads++;queue_hold_latch=queue_holds(); } ownership_step(result,now); }
            release_step(command,result);   /* a lost queue read cancels a release (ambiguity holds); a disarmed view may settle it */
            queue_settle(now);setting_settle(now);
            if(result>0) skip_notice();
            if(result>0&&!cat_busy(&client)) lyrics_request(now);
            if(result>0&&!cat_busy(&client)) shuffle_after_step(now);
            lv_timer_set_period(timer,tick_period());
            /* the STATUS before it already rendered: an identical view (the usual poll) repaints and re-lays out nothing */
            if(result<0||valid!=was_valid||memcmp(&queue_before,&client.queue,sizeof queue_before)||rel.active!=was_rel||owner_seen!=was_owner
               ||home_spotify!=was_home||queue_hold_latch!=was_latch||queue_wait!=was_queue_wait||setting_wait!=was_setting) render();
            return;
        }
        if(command==CAT_LYRICS) {   /* a read-only side view, like queue_status */
            if(result<0) valid=false;
            lyrics_take(result,now);
            lv_timer_set_period(timer,tick_period());render();
            if(!cat_busy(&client)) lyrics_request(now);
            return;
        }
        if(command==CAT_PAIRING) {
            bool awaiting=awaiting_code(), shown=false, expired=false;
            bool matches=result>0&&client.ok&&client.pairing.valid&&awaiting
                &&client.pairing.authorization_id==client.state.authorization.id&&!strcmp(client.pairing.instance,client.native_instance);
            if(matches&&client.request_started<=UINT64_MAX-client.pairing.remaining_ms) {
                uint64_t candidate=client.request_started+client.pairing.remaining_ms;
                if(!code_deadline||candidate<code_deadline) code_deadline=candidate;
                if(now<code_deadline) {
                    const char *code=client.pairing.user_code;size_t length=strlen(code),used=0;
                    for(size_t i=0;i<length;i++) { if(i==16) shown_code[used++]='\n';shown_code[used++]=code[i]; }
                    shown_code[used]=0;shown=used>0;
                    lv_obj_set_style_text_font(auth_code,length>12?user_face(14):user_face(20),0);
                    lv_label_set_text_static(auth_code,shown_code);
                } else { clear_code();expired=true; }
            } else clear_code();
            cat_clear_pairing(&client);
            /* no code (no answer, a refusal, a reply for another attempt): never a dead end, fetch again after a backoff */
            if(shown||expired||!awaiting) { code_fetched=true;if(shown) { code_failures=0;code_retry_at=0; } }
            else pair_failed(now);
            if(result<0) valid=false;
            last_poll=now;lv_timer_set_period(timer,tick_period());render();return;
        }
        valid=result>0;
        if(valid&&!client.state.grant_present) notice_forget();   /* signed out or the sign-in lost: an older failure is moot */
        if(valid&&recovering()&&!was_recovering) { control_wait=CAT_STATUS;control_generation=control_deadline=0;clear_page();clear_code();code_fetched=false; }
        /* native is busy with a track (a Select, next/previous, the queue's own advance, a seek or a Like) while the catalog
         * rows and generation stay exactly as they were (CONTRACT-v8 Select): the window stays laid out, its rows only
         * disabled. Tearing it down there blanked the list and scrolled it to the top on every track change. */
        if(!valid||!client.state.grant_present||catalog_busy()||(client.state.error[0]&&!retained_window())) clear_page();
        else page_visible=true;
        bool control=command==CAT_PAUSE||command==CAT_RESUME||command==CAT_STOP;
        bool stop_settled=control_wait==CAT_STOP&&result>0&&client.ok&&!client.state.playback.failed&&control_confirmed()
            &&!client.state.load_queued&&!client.state.busy;
        /* A refusal clears the pending gesture. The authoritative response state
         * is rendered below; a subsequent user tap uses its current generation. */
        if(control_wait!=CAT_STATUS&&(result<0||!client.ok||client.state.playback.failed||control_confirmed())) control_wait=CAT_STATUS;
        if(control&&result>0&&client.ok&&!client.accepted) control_wait=CAT_STATUS;
        /* Recovery Pause only edits the retained intent; its accepted reply is
         * complete even while the replacement Player is still loading. */
        if((command==CAT_PAUSE||command==CAT_RESUME)&&result>0&&client.ok&&client.state.reconnecting) control_wait=CAT_STATUS;
        if(library_command(command)&&result>0) {
            if(client.ok&&client.accepted) {
                list_refusal[0]=0;admission_pending=true;loading_serial=list_serial;loading_generation=client.state.generation;
                snprintf(loading_instance,sizeof loading_instance,"%s",client.native_instance);
            }
            else snprintf(list_refusal,sizeof list_refusal,"%s",client.error[0]?client.error:"library_unavailable");
        }
        if(valid&&admission_pending&&(loading_serial!=list_serial||strcmp(loading_instance,client.native_instance))) admission_pending=false;
        if(valid&&admission_pending&&!client.state.busy&&client.state.generation>=loading_generation) {
            admission_pending=false;
            /* only a committed window is this list's answer: native's Ok(Job::Library) sets phase "ready". A failed one
             * leaves "error", and a Pause or Save admitted before this poll clears the error but not the phase */
            if(!client.state.error[0]&&!strcmp(client.state.phase,"ready")&&library()->present) owned_serial=list_serial;
        }
        if(command==CAT_SELECT&&now_known) {
            /* refused: nothing started, so nothing is playing under this name. Unconfirmed (no
             * reply): keep the name only until status shows no load for it. */
            if(result>0&&(!client.ok||!client.accepted)) { forget_now();if(view==VIEW_PLAYING) view=playing_return; }
            else now_accepted=true;
        }
        if(command==CAT_LOGOUT&&result>0&&client.ok) { forget_now();keyboard_forget();notice_forget();sheet=SHEET_NONE;view=VIEW_HOME; }
        bool queue_command=command==CAT_QUEUE_NEXT||command==CAT_QUEUE_PREVIOUS;
        if(queue_command&&(result<0||!client.ok||!client.accepted)) queue_wait=CAT_STATUS;   /* refused or unanswered: nothing queued */
        bool setting=command==CAT_SHUFFLE||command==CAT_REPEAT||command==CAT_SAVE;
        if(setting&&(result<0||!client.ok||!client.accepted)) setting_wait=CAT_STATUS;
        setting_settle(now);
        queue_settle(now);
        update_now();
        if(result>0) ownership_step(result,now);
        bool release_stop=rel.active&&command==CAT_STOP;   /* the hand-off's Stop: its failure is said once, by release_cancel */
        release_step(command,result);
        bool fire=switch_step(command,result,stop_settled);
        if(!valid) { clear_code();code_fetched=false; }
        else update_deadline(now);
        /* an accepted erase (v8.7 Logout without a grant) holds until the next STATUS can show it, not its own reply */
        if(valid&&!client.state.busy&&!(command==CAT_LOGOUT&&client.ok&&client.accepted&&erasable())) logout_pending=false;
        bool restart=restart_sent&&(command==CAT_RECOVERY_RETRY||command==CAT_AUTHORIZE);
        if(restart) restart_sent=false;
        if(valid&&!signin_error()) restart_refused=false;
        /* Restart sign-in refused: native cannot restart its sign-in from here; the screen offers Restart SpotiDisc */
        if(restart&&result>0&&!client.ok) { restart_refused=true;sp_reply("Couldn't restart sign-in"); }
        else if(release_stop) {}   /* release_cancel told the stock screen where the local play was tapped */
        else if(result<0&&command!=CAT_STATUS) sp_reply(PRODUCT_NAME " didn't answer. Try again");
        /* a refused Try again means native moved on (a new attempt, a new instance): nothing went wrong */
        else if(result>0&&!client.ok&&command!=CAT_STATUS) sp_reply(command==CAT_RECOVERY_RETRY?"Still connecting to Spotify...":refusal_message(command,client.error));
        else if(result>0&&client.ok&&client.accepted&&!poll_command(command)) notice_forget();   /* an accepted action is the news now */
        last_poll=now;lv_timer_set_period(timer,tick_period());render();
        if(fire) {
            unsigned index=sw.index;memset(&sw,0,sizeof sw);
            if(can_select()) start_select(index); else sp_say("Couldn't switch tracks");
            return;
        }
        if(visible&&valid&&awaiting_code()&&!code_fetched&&now<code_deadline&&now>=code_retry_at) { code_fetched=true;begin(CAT_PAIRING,NULL,0,0,0); }
        else if(visible&&!retry_step()&&!back_step()) reload_once();
        /* the queue view follows every STATUS, a queued next/previous and a control reply from a queue-capable native;
         * with the panel off only while Spotify holds the audio (its verdict and hand-off read the view) */
        if(!cat_busy(&client)&&valid&&client.queue_capable&&(command==CAT_STATUS||queue_command||setting||control)
           &&(!screen_off||spotify_owns_audio())) begin(CAT_QUEUE_STATUS,NULL,0,0,0);
        if(!cat_busy(&client)) lyrics_request(now);
    } else if(now-last_poll>=poll_interval()) { last_poll=now;begin(CAT_STATUS,NULL,0,0,0); }
    else if(shown_code[0]&&countdown_second(now)!=countdown_shown) render();
    else if(visible&&trouble_second(now)!=trouble_shown) render();   /* the service screen's countdown or restart progress */
}
static void open_list(list_root kind) {
    cancel_switch(NULL);list_serial++;forget_levels();back_pending.active=false;retry_find.active=false;
    root_kind=kind;view=VIEW_LIST;list_refusal[0]=0;last_library=CAT_STATUS;peek_stop();
    filtering=false;filter_query[0]=0;
    lv_obj_scroll_to_y(list,0,LV_ANIM_OFF);
}
/* ---- v8.5 search inside a library list: native filters the user's own Liked Songs, albums or playlists ---- */
static void filter_begin(void) {
    if(!filter_root_name()||!filter_query[0]) return;
    last_library=CAT_LIBRARY_FILTER;last_library_index=0;
    begin(CAT_LIBRARY_FILTER,filter_query,0,client.state.generation,0);
}
/* the same list, re-opened on other content (the matches, or the full list again): nothing of the old window shows */
static void filter_reopen(void) {
    cancel_switch(NULL);list_serial++;clear_page();list_refusal[0]=0;forget_levels();back_pending.active=false;
    lv_obj_scroll_to_y(list,0,LV_ANIM_OFF);
}
static void on_filter(const char *value) {
    if(!value||!can_act()||!filter_root_name()||!client.filter_capable) return;
    if(strlen(value)>96) { sp_say("Use a shorter search"); return; }
    snprintf(filter_query,sizeof filter_query,"%s",value);filtering=true;
    filter_reopen();filter_begin();
}
/* clear: back to the full list. Albums/Playlists: native's Back from the matches restores the unfiltered root window
 * without a provider request; Liked Songs reloads its own first window. */
static void filter_clear(void) {
    bool matches=filter_window()&&library()->can_back;
    filtering=false;filter_query[0]=0;
    filter_reopen();
    if(root_kind==ROOT_LIKED) { last_library=CAT_STATUS;begin(CAT_SAVED_TRACKS,NULL,0,0,0);return; }
    cat_command root=root_kind==ROOT_ALBUMS?CAT_LIBRARY_ALBUMS:CAT_LIBRARY_PLAYLISTS;
    if(matches) { library_action(CAT_LIBRARY_BACK,0);last_library=root; }   /* a Retry reloads the root */
    else library_action(root,0);
}
static void filter_clear_cb(lv_event_t *event);
static void filter_edit(lv_event_t *event);
/* Search: native's categorized search when advertised (a library root), else the legacy track window */
static void search_begin(void) {
    search_lib=client.search_categories_capable;
    if(search_lib) { last_library=CAT_SEARCH_CATEGORIES;last_library_index=0;begin(CAT_SEARCH_CATEGORIES,query,0,client.state.generation,0); }
    else begin(CAT_SEARCH,query,0,0,0);
}
static void library_action(cat_command command,unsigned index) {
    const cat_state *s=&client.state;
    /* the levels Back walks: an Open remembers the position it was tapped at, Back takes the parent's back */
    if(command==CAT_LIBRARY_OPEN) { if(page_current()) open_scroll=lv_obj_get_scroll_y(list);open_pending=true;restore_scroll=-1; }
    else if(command==CAT_LIBRARY_BACK) { open_pending=false;if(restore_scroll<0&&back_levels) restore_scroll=back_scroll[--back_levels]; }
    else { open_pending=false;restore_scroll=-1; }
    last_library=command;last_library_index=index;
    begin(command,NULL,0,s->generation,index);
}
static void on_query(const char *value) {
    if(!value||!can_act()) return;
    if(strlen(value)>96) { sp_say("Use a shorter search"); return; }
    keyboard_remember(value);
    snprintf(query,sizeof query,"%s",value); lv_label_set_text(query_label,query);
    clear_page();control_wait=CAT_STATUS;control_generation=control_deadline=0;
    open_list(ROOT_SEARCH);
    search_begin();
}
static bool clicked(lv_event_t *event) {
    return lv_event_get_code(event)==LV_EVENT_CLICKED&&!lv_obj_has_state(lv_event_get_target(event),LV_STATE_DISABLED);
}
static void logout(lv_event_t *event) {
    if(!clicked(event)||sheet!=SHEET_CONFIRM||!can_logout()) return;
    sheet=SHEET_NONE;cancel_switch(NULL);art_forget();release_cancel("Signing out of Spotify");local_pause_cancel(NULL);
    logout_pending=true;
    clear_page();
    begin(CAT_LOGOUT,NULL,0,0,0);
}
static void open_account(lv_event_t *event) {
    if(!clicked(event)||!can_logout()) return;
    sheet=SHEET_ACCOUNT;render();
}
static void open_about(lv_event_t *event) {
    if(!clicked(event)) return;
    sheet=SHEET_ABOUT;render();
}
static void ask_logout(lv_event_t *event) {
    if(!clicked(event)||!can_logout()) return;
    sheet=SHEET_CONFIRM;render();
}
static void close_sheet(lv_event_t *event) {
    if(lv_event_get_code(event)!=LV_EVENT_CLICKED) return;
    sheet=SHEET_NONE;render();
}
/* Home starts a new search (the recent ones show while the field is empty); the results' query row edits this one */
static void edit(lv_event_t *event) {
    if(clicked(event)&&visible&&can_act()) keyboard_open(lv_event_get_current_target(event)==query_row?query:"",on_query);
}
/* the list's own search pill: the keyboard (no song-search recents), then one library_filter */
static void filter_edit(lv_event_t *event) {
    if(clicked(event)&&visible&&can_act()&&client.filter_capable&&filter_root_name()) keyboard_open_with(filter_query,filter_hint(),false,on_filter);
}
static void filter_clear_cb(lv_event_t *event) {
    if(clicked(event)&&visible&&can_act()&&filtering) { filter_clear();render(); }
}
static void browse(lv_event_t *event) {
    list_root kind=(list_root)(uintptr_t)lv_event_get_user_data(event);
    if(!clicked(event)||!can_act()) return;
    clear_page();control_wait=CAT_STATUS;control_generation=control_deadline=0;
    open_list(kind);
    if(kind==ROOT_LIKED) begin(CAT_SAVED_TRACKS,NULL,0,0,0);
    else library_action(kind==ROOT_ALBUMS?CAT_LIBRARY_ALBUMS:kind==ROOT_RECENT?CAT_LIBRARY_RECENT:CAT_LIBRARY_PLAYLISTS,0);
}
/* a Back the list could not take yet: once it settles, up one level (or, if the level never opened, stay on the parent) */
static bool back_step(void) {
    if(!back_pending.active) return false;
    const cat_state *s=&client.state;const cat_library *l=library();
    if(view!=VIEW_LIST||!library_root()||sp_now_ms()>=back_pending.deadline) { back_pending.active=false;render();return false; }
    if(!can_act()||list_loading()) return true;
    if(s->error[0]||list_refusal[0]||!page_current()||!family_ok()||!l->present) {   /* the open failed: the parent stays */
        if(s->error[0]||list_refusal[0]) { back_pending.active=false;render(); }
        return back_pending.active;
    }
    back_pending.active=false;
    if(back_pending.after_open&&s->generation==back_pending.generation) { render();return false; }   /* nothing opened */
    if(l->can_back) { library_action(CAT_LIBRARY_BACK,0);return true; }
    render();return false;
}
static void library_retry(void) {
    const cat_state *s=&client.state;const cat_library *l=library();
    cat_command root=root_kind==ROOT_ALBUMS?CAT_LIBRARY_ALBUMS:root_kind==ROOT_RECENT?CAT_LIBRARY_RECENT:CAT_LIBRARY_PLAYLISTS;
    if(root_kind==ROOT_SEARCH) { search_begin();return; }
    if(filtering&&last_library==CAT_LIBRARY_FILTER) { filter_begin();return; }
    /* a changed library needs its root again; otherwise repeat what failed, if this window still allows it */
    if(strcmp(s->error,"library_changed")&&family_ok()&&l->present) {
        if(last_library==CAT_LIBRARY_OPEN&&containers()&&last_library_index<l->entry_count) { library_action(CAT_LIBRARY_OPEN,last_library_index);return; }
        if(last_library==CAT_LIBRARY_NEXT&&s->has_more) { library_action(CAT_LIBRARY_NEXT,0);return; }
        if(last_library==CAT_LIBRARY_PREVIOUS&&l->can_previous) { library_action(CAT_LIBRARY_PREVIOUS,0);return; }
        if(last_library==CAT_LIBRARY_BACK&&l->can_back) { library_action(CAT_LIBRARY_BACK,0);return; }
    }
    if(filtering) filter_begin(); else library_action(root,0);
}
static void retry_list(lv_event_t *event) {
    if(!clicked(event)||!can_act()) return;
    cancel_switch(NULL);
    if(library_root()) { clear_page();library_retry();return; }
    clear_page();control_wait=CAT_STATUS;control_generation=control_deadline=0;
    if(root_kind==ROOT_SEARCH&&query[0]) begin(CAT_SEARCH,query,0,0,0); else { root_kind=ROOT_LIKED;begin(CAT_SAVED_TRACKS,NULL,0,0,0); }
}
static void card_button(lv_event_t *event) {
    if(!clicked(event)) return;
    if(shown_card==CARD_WIFI) { wifi_open();return; }
    if(shown_card==CARD_CONTINUE) {
        if(can_page(true)) library_action(CAT_LIBRARY_NEXT,0);
        return;
    }
    retry_list(event);
}
static void begin_switch(unsigned index) {
    const cat_state *s=&client.state;
    memset(&sw,0,sizeof sw);
    sw.active=true;sw.index=index;sw.offset=s->offset;sw.root=root_kind;sw.catalog_generation=s->generation;
    sw.playback_generation=s->playback.generation;
    snprintf(sw.instance,sizeof sw.instance,"%s",client.native_instance);snprintf(sw.uri,sizeof sw.uri,"%s",s->tracks[index].uri);
    control_wait=CAT_STOP;control_generation=s->playback.generation;control_deadline=sp_now_ms()+15000;
    begin(CAT_STOP,NULL,0,control_generation,0);
    if(!(cat_busy(&client)&&client.command==CAT_STOP)) { memset(&sw,0,sizeof sw);control_wait=CAT_STATUS; }
    render();
}
static void row_tap(lv_event_t *event) {
    unsigned index=(unsigned)(uintptr_t)lv_event_get_user_data(event);
    if(lv_event_get_code(event)!=LV_EVENT_SHORT_CLICKED||index>=CAT_PAGE_MAX) return;
    bool current=gesture_current(&row_gestures[index]);
    if(!current||lv_obj_has_state(lv_event_get_target(event),LV_STATE_DISABLED)) return;
    if(containers()) { if(can_open(index)) library_action(CAT_LIBRARY_OPEN,index);return; }
    if(index>=client.state.count) return;
    if(can_select()) select_row(index);
    else if(can_switch()) begin_switch(index);
    else if(track_wait()) sp_say("Wait for the track to start");
}
/* hold a row to read its whole title: only that row scrolls, and the release does not select */
static void row_peek(lv_event_t *event) {
    if(lv_event_get_code(event)!=LV_EVENT_LONG_PRESSED) return;
    peek=(int)(uintptr_t)lv_event_get_user_data(event);render();
}
static void page_go(bool forward) {
    cancel_switch(NULL);page_direction=forward?1:-1;
    lv_obj_scroll_to_y(list,0,LV_ANIM_OFF);   /* the loading card shows at the top, not off-screen below */
    if(library_root()) { library_action(forward?CAT_LIBRARY_NEXT:CAT_LIBRARY_PREVIOUS,0);return; }
    const cat_state *s=&client.state;
    uint32_t offset=forward?s->offset+page_rows():s->offset-page_rows();
    begin(s->query[0]?CAT_SEARCH:CAT_SAVED_TRACKS,s->query[0]?s->query:NULL,offset,s->generation,0);
}
static void page_turn(lv_event_t *event) {
    bool forward=(bool)(uintptr_t)lv_event_get_user_data(event);
    if(lv_event_get_code(event)!=LV_EVENT_CLICKED) return;
    bool current=gesture_current(&page_gestures[forward?1:0]);
    if(!current||!can_page(forward)||lv_obj_has_state(lv_event_get_target(event),LV_STATE_DISABLED)) return;
    page_go(forward);
}
static bool touch_down(void) {
    for(lv_indev_t *in=lv_indev_get_next(NULL);in;in=lv_indev_get_next(in))
        if(lv_indev_get_type(in)==LV_INDEV_TYPE_POINTER&&lv_indev_get_state(in)==LV_INDEV_STATE_PRESSED) return true;
    return false;
}
/* Scrolling to the end of a window asks for the next one by itself, once per window: the user's own scroll is the
 * gesture, fenced like a tap to the window it ended on (instance, catalog generation, offset). A refusal or error
 * leaves the Show more button for an explicit retry. */
/* only a scroll that began under the user's finger (a drag and its momentum) may page; code-driven scrolls never do */
static void list_scroll_begin(lv_event_t *event) { (void)event;user_scroll=touch_down(); }
static void list_scroll_end(lv_event_t *event) {
    (void)event;
    const cat_state *s=&client.state;
    if(!user_scroll) return;
    user_scroll=false;
    if(!list||lv_obj_has_flag(list,LV_OBJ_FLAG_HIDDEN)||lv_obj_has_flag(next,LV_OBJ_FLAG_HIDDEN)) return;
    if(lv_obj_get_scroll_bottom(list)>8||auto_paged_generation==s->generation||!can_page(true)) return;
    auto_paged_generation=s->generation;page_go(true);
}
static void open_wifi(lv_event_t *event) { if(clicked(event)) wifi_open(); }
static void retry_recovery(lv_event_t *event) {
    if(!clicked(event)||!can_recovery_retry()) return;
    retry_hold=sp_now_ms()+1500;begin(CAT_RECOVERY_RETRY,NULL,0,0,0);
}
/* Restart SpotiDisc (trouble.c): one detached stop+start of the service, at most one a minute. The screen follows it
 * (RESTARTING, then the new service's INFO); its outcome escalates the screen if the service does not come back. */
static void restart_service(void) {
    uint64_t now=sp_now_ms();
    if(!service_restart_available()) { disc_restart();return; }
    if(!trouble_restart_ready(&restart_job,now)) { sp_say(restart_job.pid?"Already restarting...":"Just restarted. Wait a moment");return; }
    cancel_switch(NULL);local_pause_cancel(NULL);sheet=SHEET_NONE;
    if(trouble_restart_begin(&restart_job,now)) sp_say("Couldn't restart " PRODUCT_NAME);   /* S-22 on the service screen */
    last_poll=now;lv_timer_set_period(timer,tick_period());render();
}
/* the service screen's two pills: what each one does is the screen's current choice (render_service) */
static void trouble_tap(lv_event_t *event) {
    if(!clicked(event)) return;
    trouble_action action=lv_event_get_user_data(event)?trouble_actions[1]:trouble_actions[0];
    if(action==TROUBLE_ACT_RESTART) restart_service();
    else if(action==TROUBLE_ACT_DISC) disc_restart();
    else if(action==TROUBLE_ACT_RETRY) {   /* check now: the countdown starts again from this attempt */
        if(cat_busy(&client)) return;   /* a check is already out */
        last_poll=sp_now_ms();begin(CAT_STATUS,NULL,0,0,0);render();
    } else if(action==TROUBLE_ACT_WIFI) wifi_open();
}
static void authorize(lv_event_t *event) {
    if(!clicked(event)||!can_enroll()) return;
    clear_code();code_fetched=false;begin(CAT_AUTHORIZE,NULL,0,0,0);
}
/* Try again after native could not erase a sign-in (logout_failed, v8.7): the same Logout the user already confirmed */
static void retry_logout(lv_event_t *event) {
    if(!clicked(event)||!can_erase_logout()) return;
    sheet=SHEET_NONE;logout_pending=true;begin(CAT_LOGOUT,NULL,0,0,0);
}
/* Try again on a failed pair-code fetch: fetch it now, the backoff starts over if this one fails too */
static void retry_code(lv_event_t *event) {
    if(!clicked(event)||!can_retry_code()) return;
    code_retry_at=0;code_fetched=true;begin(CAT_PAIRING,NULL,0,0,0);
}
/* Restart sign-in on a signed-out error: restart the sign-in from the saved grant (recovery_retry, v8.6), or a native
 * without it a new sign-in (authorize). A refusal means only restarting the service (the DISC) helps; it is said. */
static void restart_service(void);
static void restart_spotify(lv_event_t *event) {
    if(!clicked(event)||!can_restart()) return;
    /* native refused to restart its sign-in: only a fresh service (or DISC) clears that state */
    if(restart_refused) { if(service_restart_available()) restart_service(); else disc_restart();return; }
    cat_command command=client.recovery_retry_capable?CAT_RECOVERY_RETRY:CAT_AUTHORIZE;
    clear_code();code_fetched=false;begin(command,NULL,0,0,0);
    restart_sent=cat_busy(&client)&&client.command==command;
}
static void cancel_authorization(lv_event_t *event) {
    if(!clicked(event)||!can_cancel_auth()) return;
    clear_code();code_fetched=true;begin(CAT_CANCEL_AUTH,NULL,0,0,0);
}
/* between two songs Now Playing's buttons keep their look (render_playing); a tap native cannot take yet says so, on
 * its own toast, without re-laying out the screen */
static void between_refused(void) { if(np_between) sp_say("Wait for the track to start"); }
static void playback_control(lv_event_t *event) {
    cat_command command=(cat_command)(uintptr_t)lv_event_get_user_data(event);
    if(!clicked(event)) return;
    if(!can_control(command)) { between_refused();return; }
    cancel_switch(NULL);
    control_wait=command;control_generation=client.state.playback.generation;control_deadline=sp_now_ms()+15000;
    begin(command,NULL,0,control_generation,0);
}
/* Play / Shuffle from an album or playlist header: the same explicit row Select a tap sends (row 1, or a random row),
 * and for Shuffle one shuffle-on once native's queue view names the new playback. Nothing else is replayed. */
static struct { bool active; uint64_t from_generation, deadline; } shuffle_after;
static void context_play_cb(lv_event_t *event) {
    bool shuffle=(bool)(uintptr_t)lv_event_get_user_data(event);
    const cat_state *s=&client.state;
    if(!clicked(event)||!s->count||s->offset!=0) return;
    unsigned index=shuffle?(unsigned)(sp_now_ms()%s->count):0;
    uint64_t before=s->playback.generation;
    if(can_select()) select_row(index); else if(can_switch()) begin_switch(index); else return;
    if(shuffle&&client.shuffle_capable) { shuffle_after.active=true;shuffle_after.from_generation=before;shuffle_after.deadline=sp_now_ms()+20000; }
}
static void shuffle_after_step(uint64_t now) {
    if(!shuffle_after.active) return;
    const cat_queue *q=queue_now();
    if(now>=shuffle_after.deadline||!valid) { shuffle_after.active=false;return; }
    if(!q||q->generation==shuffle_after.from_generation) return;
    shuffle_after.active=false;
    if(q->shuffle||!can_setting(CAT_SHUFFLE)) return;
    setting_wait=CAT_SHUFFLE;setting_value=1;setting_deadline=now+6000;
    begin(CAT_SHUFFLE,NULL,0,client.state.playback.generation,1);
    if(!(cat_busy(&client)&&client.command==CAT_SHUFFLE)) setting_wait=CAT_STATUS;
}
bool spotify_scrubbing(void) { return scrubbing&&!scrub_lifted(); }
static bool can_seek(void) {
    const cat_playback *p=&client.state.playback;uint64_t at,length;
    return client.seek_capable&&valid&&!client.state.reconnecting&&!playback_failed()&&(playback_active(p)||!strcmp(p->phase,"paused"))&&!p->load_pending
        &&!p->control_pending&&control_wait==CAT_STATUS&&queue_wait==CAT_STATUS&&!catalog_request()&&progress_numbers(&at,&length);
}
/* The side the host's back swipe starts from: the left, unless a flavor that can mirror its gestures says otherwise */
#ifndef SPOTIFY_BACK_RIGHT
#define SPOTIFY_BACK_RIGHT() false
#endif
/* The ring band along the glass also holds the back-swipe strip (9 o'clock; 3 o'clock when mirrored) and the pull-down strip (top,
 * 12 o'clock). A press there is nobody's until it moves (#43): along the ring it is handed to the scrubber, across it
 * (the swipes go inward) it stays the screen's gesture and the ring lets go of it. */
#define RING_BACK_STRIP 64
#define RING_PULL_STRIP 40
/* px a finger travels ALONG the ring before a press is a scrub: this panel's taps wobble 10-16 px (the tap guard in
 * theme_kit.c uses 16), and only motion around the circle counts, so a rim tap or resting thumb never seeks */
#define RING_DRAG_MIN 16
/* px a finger can move between two reads of the panel */
#define RING_REPRESS_MAX 48
static bool ring_travelled(lv_point_t from,lv_point_t to) {
    int64_t rx=from.x-180,ry=from.y-180,dx=to.x-from.x,dy=to.y-from.y;
    int64_t cross=dx*ry-dy*rx;   /* |cross| / |r| = travel along the tangent at the press point */
    return cross*cross>=(int64_t)RING_DRAG_MIN*RING_DRAG_MIN*(rx*rx+ry*ry);
}
static bool ring_strip(lv_point_t p) { return (SPOTIFY_BACK_RIGHT()?p.x>360-RING_BACK_STRIP:p.x<RING_BACK_STRIP)||p.y<RING_PULL_STRIP; }
/* where a press in a strip goes: 1 to the scrubber (16 px along the ring, at least twice what it moved across it: a level
 * swipe from the strip's far corners is up to 1.2 times), -1 to the screen's gestures, 0 not clear yet */
static int ring_strip_owner(lv_point_t from,lv_point_t to) {
    int64_t rx=from.x-180,ry=from.y-180,dx=to.x-from.x,dy=to.y-from.y;
    int64_t along=llabs(dx*ry-dy*rx),across=llabs(dx*rx+dy*ry);
    if(ring_travelled(from,to)&&along>=2*across) return 1;
    return across*across>=(int64_t)RING_DRAG_MIN*RING_DRAG_MIN*(rx*rx+ry*ry)?-1:0;
}
/* a press in a strip: OFFERED until it moves, then the scrubber's, or REFUSED (the screen's gesture) until it lifts. Also
 * REFUSED: any press while native takes no seek, and what is left of one whose scrub was cancelled. LVGL's arc turns
 * under every finger, so the ring is put back at each event */
static enum { STRIP_NONE, STRIP_OFFERED, STRIP_REFUSED } strip_press;
/* the ring is a line bent round, not a loop: a drag past 12 o'clock stays at the end it left by until it comes back */
static lv_point_t scrub_last;
static int scrub_pin;        /* 1 held at the end, -1 at the start */
/* The ring's value is the finger's own angle: LVGL's arc turns toward it at a limited rate, so a quick drag from far off
 * the playhead would let go somewhere in between */
static void scrub_follow(lv_point_t p) {
    if(p.y<180&&scrub_last.y<180) {
        if(scrub_last.x<180&&p.x>=180) scrub_pin++;
        else if(scrub_last.x>=180&&p.x<180) scrub_pin--;
    }
    scrub_last=p;
    float turn=atan2f((float)(p.x-180),(float)(180-p.y))/6.2831853f;   /* clockwise from 12 o'clock */
    int32_t value=(int32_t)((turn<0?turn+1:turn)*1000);
    lv_arc_set_value(now_ring,scrub_pin>0?1000:scrub_pin<0?0:value);
}
static lv_point_t scrub_from;
static bool scrub_moved;
/* the playback a scrub started on, and its length: a scrub never seeks another track (an auto-advance under the finger)
 * nor maps the finger onto another length */
static uint64_t scrub_generation, scrub_length;
/* every way a scrub ends: the ring back to its thin, knobless look; restore puts the arc back where the finger found it */
static void scrub_end(bool restore) {
    scrubbing=false;strip_press=STRIP_REFUSED;scrub_pin=0;
    lv_obj_set_style_arc_width(now_ring,4,LV_PART_INDICATOR);lv_obj_set_style_arc_width(now_ring,4,LV_PART_MAIN);
    lv_obj_set_style_bg_opa(now_ring,LV_OPA_TRANSP,LV_PART_KNOB);
    if(restore) lv_arc_set_value(now_ring,scrub_restore);
    /* cancelled under the finger: that touch is over until it lifts. LVGL forgets a pressed object whenever a poll disables
     * or hides some widget, and would press the ring anew: the old song's drag would seek in the new one */
    if(scrub_indev&&lv_indev_get_state(scrub_indev)==LV_INDEV_STATE_PRESSED) lv_indev_wait_release(scrub_indev);
    scrub_indev=NULL;
}
/* the scrub still belongs to what is playing: same playback generation, same known length */
static bool scrub_current(uint64_t *length) {
    uint64_t at;
    return progress_numbers(&at,length)&&client.state.playback.generation==scrub_generation&&*length==scrub_length;
}
/* the finger-down look, bound to the track it starts on */
static void scrub_start(bool moved) {
    uint64_t at;
    progress_numbers(&at,&scrub_length);scrub_generation=client.state.playback.generation;
    scrubbing=true;scrub_moved=moved;scrub_pin=0;
    lv_obj_set_style_arc_width(now_ring,8,LV_PART_INDICATOR);lv_obj_set_style_arc_width(now_ring,8,LV_PART_MAIN);
    lv_obj_set_style_bg_opa(now_ring,LV_OPA_COVER,LV_PART_KNOB);
}
static void ring_scrub(lv_event_t *event) {
    lv_event_code_t code=lv_event_get_code(event);uint64_t length;
    lv_indev_t *indev=lv_indev_active();lv_point_t p={0};
    if(indev) lv_indev_get_point(indev,&p);
    if(code==LV_EVENT_PRESSED&&scrubbing&&indev) {
        /* Pressed anew in mid-scrub (LVGL forgot the ring, see scrub_end): where the finger was, the same drag goes on.
         * Elsewhere it is another touch, whose lift went unseen: the old drag is dropped and this press starts afresh */
        if(abs(p.x-scrub_last.x)<=RING_REPRESS_MAX&&abs(p.y-scrub_last.y)<=RING_REPRESS_MAX) {
            if(!can_seek()) { scrub_end(true);render(); }
            return;
        }
        scrub_indev=NULL;scrub_end(true);
    }
    if(code==LV_EVENT_PRESSED) {
        strip_press=STRIP_NONE;
        scrub_restore=lv_arc_get_value(now_ring);
        if(indev) scrub_from=scrub_last=p;
        scrub_indev=indev;
        if(!can_seek()) { strip_press=STRIP_REFUSED;return; }
        if(indev&&ring_strip(p)) { strip_press=STRIP_OFFERED;return; }
        scrub_start(!indev);   /* no pointer to measure (synthetic events): every press counts as a drag */
        return;
    }
    if(strip_press!=STRIP_NONE) {
        bool over=code==LV_EVENT_RELEASED||code==LV_EVENT_PRESS_LOST;
        if(!over&&code!=LV_EVENT_PRESSING&&code!=LV_EVENT_VALUE_CHANGED) return;
        int owner=over||strip_press==STRIP_REFUSED?0:ring_strip_owner(scrub_from,p);
        if(owner>0&&can_seek()) { strip_press=STRIP_NONE;scrub_start(true);scrub_last=scrub_from; }
        else {
            lv_arc_set_value(now_ring,scrub_restore);   /* LVGL's arc follows every press: put it back */
            if(over) strip_press=STRIP_NONE; else if(owner) strip_press=STRIP_REFUSED;
            return;
        }
    }
    if(!scrubbing) return;
    if(indev&&!scrub_moved&&(code==LV_EVENT_PRESSING||code==LV_EVENT_VALUE_CHANGED)) {
        scrub_moved=ring_travelled(scrub_from,p);scrub_last=p;
    }
    if(indev&&scrub_moved&&(code==LV_EVENT_PRESSING||code==LV_EVENT_VALUE_CHANGED)) scrub_follow(p);
    /* the track moved on (or its position/length became unknown) under the finger: cancel, nothing is sought */
    if(!scrub_current(&length)) { scrub_end(true);render();return; }
    uint64_t target=(uint64_t)lv_arc_get_value(now_ring)*length/1000u;
    if(code==LV_EVENT_VALUE_CHANGED&&!scrub_moved) { lv_arc_set_value(now_ring,scrub_restore);return; }   /* not a drag yet */
    if(code==LV_EVENT_VALUE_CHANGED||(code==LV_EVENT_PRESSING&&scrub_moved)) {   /* preview only: the time follows the finger */
        char a[16],b[16],text[40];clock_text(a,sizeof a,target);clock_text(b,sizeof b,length);
        snprintf(text,sizeof text,"%s / %s",a,b);label_text(now_time,text);return;
    }
    if(code==LV_EVENT_RELEASED||code==LV_EVENT_PRESS_LOST) {
        scrub_end(!scrub_moved);   /* a tap on the rim: nothing moves */
        if(scrub_moved&&code==LV_EVENT_RELEASED&&can_seek()) {
            if(target>=length) target=length-1;
            seek_target_ms=target;seek_hold_until=sp_now_ms()+4000;seek_generation=client.state.playback.generation;
            begin(CAT_SEEK,NULL,(uint32_t)target,client.state.playback.generation,0);
        }
        render();
    }
}
static void setting_control(lv_event_t *event) {
    cat_command command=(cat_command)(uintptr_t)lv_event_get_user_data(event);
    const cat_queue *q=queue_now();
    if(!clicked(event)) return;
    /* art_wait: the glass still shows the last song, whose heart this is not; between songs without a queue view nothing
     * is named to set: either way it says to wait instead of acting on (or silently refusing) a song not on the glass */
    if(art_wait||!q||!can_setting(command)) { between_refused();return; }
    int value=command==CAT_SHUFFLE?!q->shuffle:command==CAT_REPEAT?(int)next_repeat(q):!q->saved;
    setting_wait=command;setting_value=value;setting_deadline=sp_now_ms()+6000;
    begin(command,NULL,0,client.state.playback.generation,(unsigned)value);
    if(!(cat_busy(&client)&&client.command==command)) setting_wait=CAT_STATUS;
    render();
}
static void queue_control(lv_event_t *event) {
    cat_command command=(cat_command)(uintptr_t)lv_event_get_user_data(event);
    if(!clicked(event)) return;
    if(!can_queue(command)) { between_refused();return; }
    cancel_switch(NULL);
    queue_send(command);
}
static void card_toggle_cb(lv_event_t *event) {
    if(!clicked(event)) return;
    cat_command command=!strcmp(client.state.playback.phase,"paused")?CAT_RESUME:CAT_PAUSE;
    if(!can_control(command)) return;
    control_wait=command;control_generation=client.state.playback.generation;control_deadline=sp_now_ms()+15000;
    begin(command,NULL,0,control_generation,0);
}
static void open_playing(lv_event_t *event) {
    if(lv_event_get_code(event)!=LV_EVENT_CLICKED||!now_showable()||view==VIEW_PLAYING) return;
    cancel_switch(NULL);
    for(unsigned k=0;k<ART_FAILED;k++) if(art_failed[k].now) art_failed[k].used=false;   /* an explicit reopen may ask again */
    playing_return=view;view=VIEW_PLAYING;render();
}
static void leave_playing(lv_event_t *event) {
    if(lv_event_get_code(event)==LV_EVENT_CLICKED) spotify_catalog_back();
}
static void header_back(lv_event_t *event) {
    if(lv_event_get_code(event)==LV_EVENT_CLICKED&&!spotify_catalog_back()) screen_back();
}
bool spotify_catalog_back(void) {
    if(!panel) return false;
    if(keyboard_close()) return true;   /* the keyboard first: closing it searches nothing */
    if(sheet!=SHEET_NONE) { sheet=sheet==SHEET_CONFIRM&&!recovering()?SHEET_ACCOUNT:SHEET_NONE;render();return true; }
    if(valid&&!client.state.grant_present) return false;   /* sign-in and recovery have no sub-views */
    if(view==VIEW_LYRICS) { view=VIEW_PLAYING;render();return true; }   /* lyrics sit on top of Now Playing */
    if(view==VIEW_SETTINGS) { view=VIEW_HOME;render();return true; }
    if(view==VIEW_PLAYING) { view=playing_return==VIEW_PLAYING?VIEW_HOME:playing_return;render();return true; }
    if(view==VIEW_LIST) {
        cancel_switch(NULL);
        const cat_library *l=library();
        if(back_pending.active) back_pending.active=false;   /* a second Back while waiting: Home */
        /* from the matches of a search inside the list, Back returns to the full list (v8.5) */
        else if(filtering&&filter_window()&&can_act()&&page_current()) { filter_clear();render();return true; }
        /* inside an album or playlist, Back restores the parent window (native: no network request) */
        else if(library_root()&&family_ok()&&l->present&&l->can_back&&can_act()&&page_current()) { library_action(CAT_LIBRARY_BACK,0);return true; }
        else if(library_root()) {
            /* not yet: an album still opening, or inside one while a request or control is in flight. Back waits for the
             * list to settle and then goes up one level (back_step), instead of dropping to Home */
            bool opening=last_library==CAT_LIBRARY_OPEN&&(list_loading()||(cat_busy(&client)&&client.command==CAT_LIBRARY_OPEN));
            bool inside=family_ok()&&l->present&&l->can_back;
            if(opening||inside) {
                /* the parent's window is the one last laid out: anything newer, settled without an error, is the opened level */
                back_pending.active=true;back_pending.after_open=opening;back_pending.generation=rendered_generation;
                back_pending.deadline=sp_now_ms()+10000;
                render();return true;
            }
        }
        view=VIEW_HOME;peek_stop();forget_levels();lv_obj_scroll_to_y(list,0,LV_ANIM_OFF);render();return true;
    }
    return false;
}
lv_obj_t *spotify_scroller(void) {
    return list&&visible&&sheet==SHEET_NONE&&!spotify_keyboard_active()&&!lv_obj_has_flag(list,LV_OBJ_FLAG_HIDDEN)&&!lv_obj_has_flag(panel,LV_OBJ_FLAG_HIDDEN)?list:NULL;
}

