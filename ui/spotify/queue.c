/* SPDX-License-Identifier: GPL-3.0-or-later */
/* Spotify screen part: native playback queue: queue view, next/previous, armed-progression hold.
 * Included by spotify_catalog.c (one translation unit: the parts share its statics and follow its order). */
/* ---------------- native playback queue (spotify-queue/CONTRACT.md) ----------------
 * Only from a native whose INFO advertised capabilities.queue=1. The view is native's, for this INFO instance; its
 * current title/artist name the playback generation it reports and nothing else (never the browser rows). A next or
 * previous is one fenced command with the current PLAYBACK generation; accepted means queued, never Playing. */
static cat_command queue_wait=CAT_STATUS;   /* a next/previous sent and not yet settled */
static bool queue_send(cat_command command);
static uint64_t queue_wait_generation, queue_wait_deadline;
static const cat_queue *queue_view(void) {
    const cat_queue *q=&client.queue;
    return valid&&client.native_pinned&&client.queue_capable&&q->present&&!strcmp(q->instance,client.native_instance)?q:NULL;
}
/* the queue's current item IS what native reports playing: same instance and playback generation */
static const cat_queue *queue_now(void) {
    const cat_queue *q=queue_view();const cat_playback *p=&client.state.playback;
    return q&&q->has_current&&strcmp(q->kind,"none")&&q->generation&&q->generation==p->generation&&!playback_failed()?q:NULL;
}
/* native may start audio by itself: a transition is pending, or automatic progression is armed */
/* queue_hold_latch: once a queue view showed native can start audio, that stays true until a FRESH view (read for
 * the current pin) shows it disarmed. fail() clears the view and capability, so a re-pinned native's first STATUS (stopped, sink off) must not
 * read as free before its queue view arrives. Only a re-pin without queue support ends it (legacy compatibility). */
static bool queue_holds(void) {
    const cat_queue *q=queue_view();
    return q&&strcmp(q->kind,"none")&&(q->pending||q->auto_enabled);
}
static bool can_queue(cat_command command) {
    const cat_queue *q=queue_now();const cat_playback *p=&client.state.playback;
    if(!q||q->pending||queue_wait!=CAT_STATUS||!can_interrupt()||p->failed||p->join_complete||catalog_request()) return false;
    return command==CAT_QUEUE_NEXT?q->can_next:command==CAT_QUEUE_PREVIOUS?q->can_previous:false;
}
/* Shuffle and repeat (v8, capabilities.shuffle/repeat): one setting in flight at a time, fenced like next/previous,
 * settled when a fresh queue view shows the asked value, a refusal, or after 6 s. The buttons show native's state. */
static cat_command setting_wait=CAT_STATUS;
static int setting_value;
static uint64_t setting_deadline;
static bool can_setting(cat_command command) {
    const cat_queue *q=queue_now();const cat_playback *p=&client.state.playback;
    bool capable=command==CAT_SHUFFLE?client.shuffle_capable:command==CAT_REPEAT?client.repeat_capable:client.save_capable&&q&&q->has_saved;
    return capable&&q&&!q->pending&&setting_wait==CAT_STATUS&&queue_wait==CAT_STATUS&&control_wait==CAT_STATUS
        &&can_interrupt()&&!p->failed&&!catalog_request();
}
/* off -> context -> track -> off; radio has no finite context, so off <-> track there */
static cat_repeat next_repeat(const cat_queue *q) {
    bool radio=!strcmp(q->kind,"radio");
    if(q->repeat==CAT_REPEAT_OFF) return radio?CAT_REPEAT_TRACK:CAT_REPEAT_CONTEXT;
    return q->repeat==CAT_REPEAT_CONTEXT?CAT_REPEAT_TRACK:CAT_REPEAT_OFF;
}
static void setting_settle(uint64_t now) {
    if(setting_wait==CAT_STATUS||(cat_busy(&client)&&client.command==setting_wait)) return;
    const cat_queue *q=queue_now();
    if(!valid||now>=setting_deadline||!q) { setting_wait=CAT_STATUS;return; }
    if(q->error[0]&&!strncmp(q->error,"save_",5)&&setting_wait==CAT_SAVE) { setting_wait=CAT_STATUS;return; }
    bool done=setting_wait==CAT_SHUFFLE?q->shuffle==(bool)setting_value:setting_wait==CAT_REPEAT?(int)q->repeat==setting_value
        :q->has_saved&&q->saved==(bool)setting_value;
    if(done) setting_wait=CAT_STATUS;
}
/* native skips songs it cannot play (v8.1 queue.skipped, reset by the next user action): say so once per skip, so a
 * jump past a song is never a mystery. Counted per queue epoch; a lower count means native reset it. */
static uint32_t skip_seen;
static uint64_t skip_epoch;
static void skip_notice(void) {
    const cat_queue *q=queue_view();
    if(!q) return;
    if(q->epoch!=skip_epoch||q->skipped<skip_seen) { skip_epoch=q->epoch;skip_seen=0; }
    if(q->skipped>skip_seen) {
        char text[48];uint32_t n=q->skipped-skip_seen;
        if(n==1) snprintf(text,sizeof text,"Skipped an unavailable song");
        else snprintf(text,sizeof text,"Skipped %u unavailable songs",(unsigned)n);
        ui_toast(text);
    }
    skip_seen=q->skipped;
}
static const char *queue_label(void) {
    const cat_queue *q=queue_now();
    if(!q) return NULL;
    if(!strcmp(q->kind,"playlist")) return "Playlist";
    if(!strcmp(q->kind,"album")) return "Album";
    if(!strcmp(q->kind,"liked")) return "Liked Songs";
    return "Autoplay";
}
static const char *queue_message(const char *error) {
    if(!strcmp(error,"radio_unavailable")) return "Autoplay isn't available";
    if(!strcmp(error,"queue_limit")) return "Queue limit reached";
    if(!strcmp(error,"playback_failed")) return "Couldn't play this track";
    if(!strncmp(error,"save_",5)) return "Couldn't update Liked Songs";
    if(!strcmp(error,"track_unavailable")) return "These songs aren't available";
    return "Queue unavailable";
}
/* Keep the selected title only while it can still be the track native is loading or playing:
 * bind it to the first new playback generation after Select, drop it when that one ends. */
static void update_now(void) {
    const cat_state *s=&client.state;const cat_playback *p=&s->playback;
    if(!now_known||!valid) return;
    if(!s->grant_present||!client.native_pinned||strcmp(now_instance,client.native_instance)) { forget_now();return; }
    if(playback_failed()) {
        /* name a failure only when it is this Select's generation: the bound one, or, while still
         * unbound, the first new generation after native accepted the Select. The failure of the generation
         * this Select replaces (an explicit retry) is not this Select's: keep waiting. Anything else forgets. */
        if(!now_bound&&p->generation==now_before&&(now_accepted||cat_busy(&client))) return;
        if(!now_bound&&now_accepted&&p->generation!=now_before) { now_bound=true;now_generation=p->generation; }
        if(!now_bound||p->generation!=now_generation) forget_now();
        return;
    }
    bool started=playback_active(p)&&p->generation!=now_before;
    if(!now_bound) {
        if(started) { now_bound=true;now_generation=p->generation; }
        else if(now_accepted&&!s->load_queued&&!p->load_pending&&!s->busy) forget_now();
        return;
    }
    if(p->generation!=now_generation||!playback_active(p)) forget_now();
}
static const char *playback_text(void) {
    const cat_state *s=&client.state;const cat_playback *p=&s->playback;
    if(!valid) return cat_busy(&client)?"Connecting...":"Playback unavailable";
    if(s->reconnecting) return "Reconnecting...";
    if(playback_failed()) return "Couldn't play this track";
    if(sw.active) return "Switching tracks...";
    if(control_wait!=CAT_STATUS||p->control_pending) return "Updating playback...";
    if(p->load_pending||s->load_queued||!strcmp(p->phase,"loading")) return "Loading track...";
    if(!strcmp(p->phase,"playing")) return p->sink_running?"Playing":"Starting playback...";
    if(!strcmp(p->phase,"paused")) return p->sink_running?"Ending playback...":"Paused";
    if(!strcmp(p->phase,"stopped")) return p->sink_running?"Ending playback...":"Stopped";
    if(!strcmp(p->phase,"ended")) return "Track ended";
    if(!strcmp(p->phase,"closed")) return "Playback closed";
    if(cat_busy(&client)&&client.command==CAT_SELECT) return "Loading track...";
    return "Nothing playing";
}
/* The pill, the Home card and Now Playing appear only for a real selection or a real playback state. */
static bool now_showable(void) {
    const cat_state *s=&client.state;
    /* queue_holds: between two tracks of a queue (pending skip, armed progression) the next one is native's to start,
     * so Now Playing stays instead of closing for the gap */
    return s->reconnecting||now_known||sw.active||queue_now()||queue_holds()||(valid&&s->grant_present&&(playback_active(&s->playback)||s->load_queued||playback_failed()));
}
static const char *source_label(void) {
    if(queue_label()) return queue_label();
    if(!now_from) return "Spotify";
    return now_from;
}
static void cancel_switch(const char *why) {
    if(!sw.active) return;
    memset(&sw,0,sizeof sw);
    if(why) ui_toast(why);
}
/* the switch may continue only while everything the tap was made against still holds */
static bool switch_fenced(void) {
    const cat_state *s=&client.state;
    return valid&&visible&&client.native_pinned&&!strcmp(sw.instance,client.native_instance)&&s->grant_present&&!logout_pending
        &&sheet==SHEET_NONE&&view==VIEW_LIST&&root_kind==sw.root&&s->generation==sw.catalog_generation&&s->offset==sw.offset
        &&family_ok()&&!containers()&&sw.index<s->count&&!strcmp(s->tracks[sw.index].uri,sw.uri)&&!s->error[0]&&!s->busy
        &&!playback_failed()&&s->playback.generation==sw.playback_generation;
}

