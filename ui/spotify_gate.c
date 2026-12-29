/* SPDX-License-Identifier: GPL-3.0-or-later */
#include "spotify_gate.h"
#include <stdio.h>
#include <string.h>

static bool is(const char *a,const char *b) { return !strcmp(a,b); }

/* ---- requests ---- */
bool gate_is_poll(cat_command command) { return command==CAT_STATUS||command==CAT_QUEUE_STATUS; }
bool gate_is_library(cat_command command) {
    return (command>=CAT_LIBRARY_PLAYLISTS&&command<=CAT_LIBRARY_BACK)||command==CAT_SEARCH_CATEGORIES
        ||command==CAT_LIBRARY_RECENT||command==CAT_LIBRARY_FILTER;
}
bool gate_loading_catalog(const cat_client *client) {
    return cat_busy(client)&&(client->command==CAT_SEARCH||client->command==CAT_SAVED_TRACKS||gate_is_library(client->command));
}
/* a poll yields to anything; a catalog load to Stop and Logout; a pair-code fetch to Cancel */
bool gate_preempts(const cat_client *client,cat_command command) {
    return gate_is_poll(client->command)||((command==CAT_STOP||command==CAT_LOGOUT)&&gate_loading_catalog(client))
        ||(command==CAT_CANCEL_AUTH&&client->command==CAT_PAIRING);
}

/* ---- what native says ---- */
bool gate_playback_failed(const cat_state *s) {
    return s->playback.failed||is(s->playback.phase,"failed")||is(s->error,"playback_failed");
}
bool gate_playback_active(const cat_playback *p) {
    return p->load_pending||is(p->phase,"loading")||is(p->phase,"playing")||is(p->phase,"paused")||is(p->phase,"ended");
}
const cat_queue *gate_queue(gate_view v) {
    const cat_client *c=v.client;
    return v.valid&&c->native_pinned&&c->queue_capable&&c->queue.present&&is(c->queue.instance,c->native_instance)?&c->queue:NULL;
}
const cat_queue *gate_queue_now(gate_view v) {
    const cat_queue *q=gate_queue(v);const cat_state *s=&v.client->state;
    return q&&q->has_current&&!is(q->kind,"none")&&q->generation&&q->generation==s->playback.generation&&!gate_playback_failed(s)?q:NULL;
}
bool gate_queue_holds(gate_view v) {
    const cat_queue *q=gate_queue(v);
    return q&&!is(q->kind,"none")&&(q->pending||q->auto_enabled);
}
bool gate_recovery_shape(const cat_state *s) {
    return s->reconnecting||(is(s->phase,"recovering")&&!s->grant_present&&!s->error[0]
        &&is(s->authorization.phase,"idle")&&!s->authorization.phone_url[0]);
}
bool gate_awaiting_code(gate_view v) {
    const cat_state *s=&v.client->state;const cat_authorization *a=&s->authorization;
    return v.valid&&!s->grant_present&&is(a->phase,"awaiting_user")&&a->cancelable&&a->remaining_ms;
}
static bool save_unconfirmed(const cat_state *s) { return is(s->phase,"save_unconfirmed")||is(s->authorization.phase,"save_unconfirmed"); }
bool gate_signin_error(gate_view v) {
    const cat_state *s=&v.client->state;
    if(!v.valid||s->grant_present||s->reconnecting||v.pending->logout) return false;
    if(is(s->phase,"recovering")||is(s->phase,"signing_out")||is(s->authorization.phase,"awaiting_user")) return false;
    return is(s->phase,"error")||save_unconfirmed(s)||s->error[0];
}
const char *gate_refusal(const cat_state *s) {
    static const char *const reasons[]={"credentials_refused","premium_required","client_banned","authentication_failed","logout_failed"};
    if(s->grant_present||s->busy||s->reconnecting) return NULL;
    for(unsigned i=0;i<sizeof reasons/sizeof *reasons;i++)
        if(is(s->error,reasons[i])) return is(s->phase,"signed_out")||is(reasons[i],"logout_failed")?reasons[i]:NULL;
    return NULL;
}
/* native keeps such a sign-in, refused */
bool gate_vault_trouble(const cat_state *s) {
    return !s->grant_present&&!s->busy&&!s->reconnecting&&(is(s->error,"vault_failed")||is(s->error,"vault_unconfirmed")||save_unconfirmed(s));
}
/* native admits Authorize (erase, then pair) and Logout (erase) after a refusal reason (only an opted-in STATUS to an
 * auth_recovery native carries one) and, when INFO advertised it, on a sign-in it failed to save or may not have saved */
bool gate_erasable(const cat_client *c) {
    return gate_refusal(&c->state)||(c->auth_recovery_capable&&gate_vault_trouble(&c->state));
}

/* ---- may it be sent? ----
 * The clauses the gates share, named once; every gate also needs a valid last exchange. A gate lists what it needs, and
 * what it leaves out is deliberate: gate_test.c holds the whole table. */
enum {
    VISIBLE=1<<0, PINNED=1<<1, NO_LOGOUT=1<<2,
    GRANT=1<<3, NO_GRANT=1<<4, AUTHORIZED=1<<5,     /* AUTHORIZED: the sign-in itself is complete, not only granted */
    NOT_BUSY=1<<6, NO_LOAD=1<<7,                    /* native's catalog actor; a queued track load */
    CONTROL_FREE=1<<8, PLAYER_FREE=1<<9,            /* our Pause/Resume/Stop; one native still has pending */
    LINK=1<<10,                                     /* nothing on the wire but a poll, which yields */
    LINK_OR_LOAD=1<<11, LINK_OR_PAIRING=1<<12       /* or a catalog load / a pair-code fetch (gate_preempts) */
};
static bool meets(gate_view v,unsigned need) {
    const cat_client *c=v.client;const cat_state *s=&c->state;const gate_pending *w=v.pending;
    bool link=!cat_busy(c)||gate_is_poll(c->command);
    return v.valid
        &&(!(need&VISIBLE)||v.visible)&&(!(need&PINNED)||c->native_pinned)&&(!(need&NO_LOGOUT)||!w->logout)
        &&(!(need&GRANT)||s->grant_present)&&(!(need&NO_GRANT)||!s->grant_present)
        &&(!(need&AUTHORIZED)||is(s->authorization.phase,"complete"))
        &&(!(need&NOT_BUSY)||!s->busy)&&(!(need&NO_LOAD)||!s->load_queued)
        &&(!(need&CONTROL_FREE)||!gate_busy(&w->control))&&(!(need&PLAYER_FREE)||!s->playback.control_pending)
        &&(!(need&LINK)||link)&&(!(need&LINK_OR_LOAD)||link||gate_loading_catalog(c))
        &&(!(need&LINK_OR_PAIRING)||link||c->command==CAT_PAIRING);
}
bool gate_browse(gate_view v) {
    return meets(v,VISIBLE|NO_LOGOUT|GRANT|NOT_BUSY|NO_LOAD|CONTROL_FREE|PLAYER_FREE|LINK);
}
/* playback commands act over a catalog load, also from Home and Quick Settings (no VISIBLE) */
static bool interrupt(gate_view v) {
    return meets(v,PINNED|NO_LOGOUT|GRANT|AUTHORIZED|CONTROL_FREE|PLAYER_FREE|LINK_OR_LOAD);
}
static bool recovery_interrupt(gate_view v) {
    return gate_recovery_shape(&v.client->state)&&meets(v,PINNED|NO_LOGOUT|LINK);
}
bool gate_control(gate_view v,cat_command command) {
    const cat_client *c=v.client;const cat_state *s=&c->state;const cat_playback *p=&s->playback;
    bool stop=command==CAT_STOP, pause=command==CAT_PAUSE, resume=command==CAT_RESUME;
    if(!stop&&!pause&&!resume) return false;
    /* while native restores a session these edit what it will do once back: there is no Player to ask about */
    if(v.valid&&(stop?gate_recovery_shape(s):s->reconnecting)) return recovery_interrupt(v)&&!gate_busy(&v.pending->control);
    if(!interrupt(v)||p->failed||p->join_complete) return false;
    /* a stopped Player with a pending, armed or unproven queue: native Stop drops the refill and disarms */
    if(stop) return gate_loading_catalog(c)||s->busy||s->load_queued||gate_playback_active(p)||gate_queue_holds(v)||v.pending->queue_latch;
    if(gate_loading_catalog(c)||p->load_pending) return false;
    return pause?is(p->phase,"playing")&&p->sink_running:is(p->phase,"paused")&&!p->sink_running;
}
bool gate_step(gate_view v,cat_command command) {
    const cat_queue *q=gate_queue_now(v);const cat_playback *p=&v.client->state.playback;
    if(!q||q->pending||gate_busy(&v.pending->step)||!interrupt(v)||p->join_complete||gate_loading_catalog(v.client)) return false;
    return command==CAT_QUEUE_NEXT?q->can_next:command==CAT_QUEUE_PREVIOUS&&q->can_previous;
}
bool gate_setting(gate_view v,cat_command command) {
    const cat_client *c=v.client;const cat_queue *q=gate_queue_now(v);
    if(!q||q->pending||gate_busy(&v.pending->setting)||gate_busy(&v.pending->step)||!interrupt(v)||gate_loading_catalog(c)) return false;
    return command==CAT_SHUFFLE?c->shuffle_capable:command==CAT_REPEAT?c->repeat_capable:c->save_capable&&q->has_saved;
}
bool gate_seek(gate_view v) {
    const cat_client *c=v.client;const cat_state *s=&c->state;const cat_playback *p=&s->playback;
    return meets(v,CONTROL_FREE|PLAYER_FREE)&&c->seek_capable&&!s->reconnecting&&!gate_playback_failed(s)&&gate_playback_active(p)
        &&!p->load_pending&&!gate_busy(&v.pending->step)&&!gate_loading_catalog(c);
}
/* Native Select refuses ("playback_busy") unless playback is idle or stopped with no load or control pending
 * (enrollment.rs dispatch). Container windows refuse Select entirely. */
bool gate_select(gate_view v) {
    const cat_state *s=&v.client->state;const cat_playback *p=&s->playback;
    if(cat_library_is_container(&s->library)) return false;
    /* After a failure only an explicit row tap retries. Native admits that Select despite the failed Player's own
     * sink/load/control flags (it retires the old Player first), so those are not asked about. A queued control is
     * refused by native (playback_busy): shown, never retried and never read as a release. */
    if(gate_playback_failed(s))
        return meets(v,VISIBLE|PINNED|NO_LOGOUT|GRANT|AUTHORIZED|NOT_BUSY|NO_LOAD|CONTROL_FREE|LINK)&&(!s->error[0]||is(s->error,"playback_failed"));
    return gate_browse(v)&&!s->error[0]&&!p->load_pending&&!p->join_complete&&(is(p->phase,"idle")||is(p->phase,"stopped"));
}
bool gate_switch(gate_view v) {
    const cat_state *s=&v.client->state;const cat_playback *p=&s->playback;
    return !cat_library_is_container(&s->library)&&gate_browse(v)&&!s->error[0]&&!p->failed&&!p->join_complete&&!p->load_pending
        &&(is(p->phase,"playing")||is(p->phase,"paused")||is(p->phase,"ended"))&&gate_control(v,CAT_STOP);
}
bool gate_open(gate_view v,unsigned index) {
    const cat_library *l=&v.client->state.library;
    return cat_library_is_container(l)&&index<l->entry_count&&gate_browse(v)&&meets(v,PINNED);
}
bool gate_page(gate_view v,bool library,bool forward,unsigned rows) {
    const cat_state *s=&v.client->state;
    if(!gate_browse(v)||!meets(v,PINNED)) return false;
    if(library) return s->library.present&&(forward?s->has_more:s->library.can_previous);
    return s->paging_qualified&&!s->error[0]&&(forward?s->has_more&&s->offset<=UINT32_MAX-rows:s->offset>=rows);
}
/* a request in flight does not hide Sign in: the button is on the glass through every poll, and begin() drops the tap */
bool gate_enroll(gate_view v) {
    const cat_state *s=&v.client->state;
    if(!meets(v,VISIBLE|PINNED|NO_LOGOUT|NO_GRANT|NOT_BUSY)) return false;
    return is(s->phase,"signed_out")||is(s->phase,"canceled")||is(s->phase,"expired")||is(s->phase,"denied")
        ||is(s->error,"setup_required")   /* native admits a new sign-in there */
        ||gate_erasable(v.client)||(is(s->phase,"error")&&s->authorization.id&&is(s->error,"authorization_failed"));
}
bool gate_erase(gate_view v) { return meets(v,VISIBLE|PINNED|NO_LOGOUT|NOT_BUSY|LINK)&&gate_erasable(v.client); }
bool gate_logout(gate_view v) { return interrupt(v)||recovery_interrupt(v)||gate_erase(v); }
/* not while an attempt runs (retry_in_ms 0) */
bool gate_recovery_retry(gate_view v) {
    const cat_state *s=&v.client->state;
    return v.client->recovery_retry_capable&&recovery_interrupt(v)&&!s->reconnecting&&(!s->recovery.present||s->recovery.retry_in_ms>0);
}
bool gate_restart(gate_view v) { return meets(v,VISIBLE|PINNED|NOT_BUSY|LINK)&&gate_signin_error(v)&&!gate_enroll(v); }
bool gate_cancel_auth(gate_view v) {
    const cat_authorization *a=&v.client->state.authorization;
    return meets(v,VISIBLE|PINNED|NO_GRANT|LINK_OR_PAIRING)&&a->id&&a->cancelable;
}
bool gate_pairing(gate_view v) { return meets(v,VISIBLE|PINNED|LINK)&&gate_awaiting_code(v); }

/* ---- pending: its transitions ---- */
static bool is_step(cat_command c) { return c==CAT_QUEUE_NEXT||c==CAT_QUEUE_PREVIOUS; }
static bool is_setting(cat_command c) { return c==CAT_SHUFFLE||c==CAT_REPEAT||c==CAT_SAVE; }
void gate_send_failed(gate_pending *w,cat_command command) {
    gate_clear(&w->control);   /* the link itself is in doubt: no control can be followed */
    if(command==CAT_LOGOUT) w->logout=false;
    if(is_step(command)) gate_clear(&w->step);
    if(is_setting(command)) gate_clear(&w->setting);
}
/* a setting is left to the next views and its deadline: native may well have taken it before the link broke */
void gate_repinned(gate_pending *w,bool other_native) {
    gate_clear(&w->control);gate_clear(&w->step);w->logout=false;
    if(other_native) { w->load.owned=0;w->load.pending=false; }
}
static bool control_confirmed(gate_view v) {
    const cat_state *s=&v.client->state;const cat_playback *p=&s->playback;const gate_op *op=&v.pending->control;
    if(p->generation!=op->generation||p->control_pending||p->load_pending) return false;
    if(op->command==CAT_PAUSE) return is(p->phase,"paused")&&!p->sink_running;
    if(op->command==CAT_RESUME) return is(p->phase,"playing")&&p->sink_running;
    return op->command==CAT_STOP&&(is(p->phase,"stopped")||(is(p->phase,"idle")&&!s->load_queued))&&!p->sink_running;
}
/* settled: native moved to another generation, or shows nothing pending for the one we left, or failed */
static void step_settle(gate_view v,gate_op *op,uint64_t now) {
    if(!gate_busy(op)||(cat_busy(v.client)&&v.client->command==op->command)) return;
    const cat_queue *q=gate_queue(v);const cat_state *s=&v.client->state;
    if(!v.valid||gate_playback_failed(s)||now>=op->deadline) { gate_clear(op);return; }
    if(!q||q->pending) return;
    /* moved on, or native answered the step authoritatively for the same generation: an error or no queue left */
    if((s->playback.generation!=op->generation&&q->generation==s->playback.generation)||q->error[0]||is(q->kind,"none")) gate_clear(op);
}
/* settled when a fresh queue view shows the asked value or a failed Like, or nothing is left to set */
static void setting_settle(gate_view v,gate_op *op,uint64_t now) {
    if(!gate_busy(op)||(cat_busy(v.client)&&v.client->command==op->command)) return;
    const cat_queue *q=gate_queue_now(v);
    bool done=!v.valid||now>=op->deadline||!q
        ||(op->command==CAT_SAVE&&(!strncmp(q->error,"save_",5)||(q->has_saved&&q->saved==(bool)op->value)))
        ||(op->command==CAT_SHUFFLE&&q->shuffle==(bool)op->value)||(op->command==CAT_REPEAT&&(int)q->repeat==op->value);
    if(done) gate_clear(op);
}
void gate_queue_reply(gate_view v,gate_pending *w,uint64_t now) { step_settle(v,&w->step,now);setting_settle(v,&w->setting,now); }
bool gate_reply(gate_view v,gate_pending *w,cat_command command,bool answered,uint64_t now) {
    const cat_client *c=v.client;const cat_state *s=&c->state;
    bool ok=answered&&c->ok, taken=ok&&c->accepted, confirmed=control_confirmed(v);
    bool stopped=w->control.command==CAT_STOP&&ok&&!s->playback.failed&&confirmed&&!s->load_queued&&!s->busy;
    bool control=command==CAT_PAUSE||command==CAT_RESUME||command==CAT_STOP;
    /* any failed or refused exchange ends a control: the state it left behind is drawn, and the next tap asks afresh.
     * A recovery Pause or Resume only edits the retained intent: its reply completes it while the new Player loads. */
    if(!ok||s->playback.failed||confirmed||(control&&!taken)||(control&&command!=CAT_STOP&&s->reconnecting)) gate_clear(&w->control);
    if(is_step(command)&&!taken) gate_clear(&w->step);
    if(is_setting(command)&&!taken) gate_clear(&w->setting);
    gate_queue_reply(v,w,now);
    return stopped;
}
/* an accepted erase (v8.7 Logout without a grant) holds until the next STATUS can show it, not its own reply */
void gate_logout_reply(gate_view v,gate_pending *w,cat_command command) {
    const cat_client *c=v.client;
    if(v.valid&&!c->state.busy&&!(command==CAT_LOGOUT&&c->ok&&c->accepted&&gate_erasable(c))) w->logout=false;
}
void gate_load_accepted(const cat_client *c,gate_pending *w,uint64_t list_serial) {
    w->load.pending=true;w->load.serial=list_serial;w->load.generation=c->state.generation;
    snprintf(w->load.instance,sizeof w->load.instance,"%s",c->native_instance);
}
/* an admission settles once, with the first state that is not busy at or after its generation. Only a committed window is
 * this list's answer: native's Ok(Job::Library) sets phase "ready". A failed one leaves "error", and a Pause or Save
 * admitted before this poll clears the error but not the phase. */
void gate_load_reply(gate_view v,gate_pending *w,uint64_t list_serial) {
    const cat_client *c=v.client;const cat_state *s=&c->state;
    if(!v.valid||!w->load.pending) return;
    if(w->load.serial!=list_serial||!is(w->load.instance,c->native_instance)) { w->load.pending=false;return; }
    if(s->busy||s->generation<w->load.generation) return;
    w->load.pending=false;
    if(!s->error[0]&&is(s->phase,"ready")&&s->library.present) w->load.owned=list_serial;
}
void gate_row_take(gate_row *row,const cat_client *c,unsigned index) {
    const cat_state *s=&c->state;
    row->generation=s->generation;row->offset=s->offset;row->index=index;
    snprintf(row->instance,sizeof row->instance,"%s",c->native_instance);snprintf(row->uri,sizeof row->uri,"%s",s->tracks[index].uri);
}
bool gate_row_holds(const gate_row *row,const cat_client *c) {
    const cat_state *s=&c->state;
    return c->native_pinned&&is(row->instance,c->native_instance)&&s->generation==row->generation&&s->offset==row->offset
        &&row->index<s->count&&is(row->uri,s->tracks[row->index].uri)&&!cat_library_is_container(&s->library);
}
