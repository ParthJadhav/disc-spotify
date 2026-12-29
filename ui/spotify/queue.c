/* SPDX-License-Identifier: GPL-3.0-or-later */
/* Spotify screen part: native playback queue: queue view, next/previous, armed-progression hold.
 * Included by spotify_catalog.c (one translation unit: the parts share its statics and follow its order). */
/* ---------------- native playback queue (spotify-queue/CONTRACT.md) ----------------
 * Only from a native whose INFO advertised capabilities.queue=1. The view is native's, for this INFO instance; its
 * current title/artist name the playback generation it reports and nothing else (never the browser rows). A next or
 * previous is one fenced command with the current PLAYBACK generation; accepted means queued, never Playing. */
static bool queue_send(cat_command command);
/* Shuffle, repeat and Like (v8, capabilities.shuffle/repeat/save): one setting in flight at a time, fenced like
 * next/previous (gate_setting). The buttons show native's state. */
/* off -> context -> track -> off; radio has no finite context, so off <-> track there */
static cat_repeat next_repeat(const cat_queue *q) {
    bool radio=!strcmp(q->kind,"radio");
    if(q->repeat==CAT_REPEAT_OFF) return radio?CAT_REPEAT_TRACK:CAT_REPEAT_CONTEXT;
    return q->repeat==CAT_REPEAT_CONTEXT?CAT_REPEAT_TRACK:CAT_REPEAT_OFF;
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
        sp_say(text);
    }
    skip_seen=q->skipped;
}
static const char *queue_message(const char *error) {
    if(!strcmp(error,"radio_unavailable")) return "Autoplay isn't available";
    if(!strcmp(error,"queue_limit")) return "Queue limit reached";
    if(!strcmp(error,"playback_failed")) return "Couldn't play this track";
    if(!strcmp(error,"save_forbidden")) return "Liked Songs can't be changed";
    if(!strncmp(error,"save_",5)) return "Couldn't update Liked Songs";
    if(!strcmp(error,"track_unavailable")) return "These songs aren't available";
    return "Up next isn't available";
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
    bool started=gate_playback_active(p)&&p->generation!=now_before;
    if(!now_bound) {
        if(started) { now_bound=true;now_generation=p->generation; }
        else if(now_accepted&&!s->load_queued&&!p->load_pending&&!s->busy) forget_now();
        return;
    }
    if(p->generation!=now_generation||!gate_playback_active(p)) forget_now();
}
static const char *playback_text(void) {
    const cat_state *s=&client.state;const cat_playback *p=&s->playback;
    if(!valid) return cat_busy(&client)?"Connecting...":"Playback unavailable";
    /* native keeps the track up to 10 min; v8.8 says why it waits (no Wi-Fi link first, as on the recovery screen) */
    if(s->reconnecting) return trouble_reconnecting_words(s->reconnecting_reason,wifi_link());
    if(playback_failed()) return trouble_playback_words(p->failure);   /* v8.8: the part that failed, when native says */
    if(sw.active) return "Switching tracks...";
    if(gate_busy(&pending.control)||p->control_pending) return "Updating playback...";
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
    return s->reconnecting||now_known||sw.active||queue_now()||queue_holds()||(valid&&s->grant_present&&(gate_playback_active(&s->playback)||s->load_queued||playback_failed()));
}
static void cancel_switch(const char *why) {
    if(!sw.active) return;
    memset(&sw,0,sizeof sw);
    if(why) sp_say(why);
}
/* the switch may continue only while everything the tap was made against still holds */
static bool switch_fenced(void) {
    const cat_state *s=&client.state;
    return valid&&visible&&s->grant_present&&!pending.logout&&sheet==SHEET_NONE&&view==VIEW_LIST&&root_kind==sw.root
        &&family_ok()&&gate_row_holds(&sw.row,&client)&&!s->error[0]&&!s->busy
        &&!playback_failed()&&s->playback.generation==sw.playback_generation;
}

