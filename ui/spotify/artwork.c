/* SPDX-License-Identifier: GPL-3.0-or-later */
/* Spotify screen part: artwork: exact-binding cache, worker scheduling.
 * Included by spotify_catalog.c (one translation unit: the parts share its statics and follow its order). */
/* ---------------- artwork (spotify-art/README.md) ----------------
 * Exact bindings only. A row thumbnail (64 px source, 42 px shown) belongs to INFO instance + art epoch + catalog
 * generation + the handle the current manifest names for that row index. The Now Playing cover (300 -> 148, or
 * 300 -> 360 for Settings' full-circle look) belongs to instance + epoch + playback generation: native's `now` is the Selected pair bound to that playback generation,
 * so it may keep its pixels when a page change re-issues the handle. Nothing is guessed from titles or URIs; when
 * a binding does not hold the placeholder shows. Decoded pixels live in a bounded LRU (ART_BUDGET); entries whose
 * bindings can never return are freed at once, unbound ones go oldest first. One worker job at a time: Now Playing
 * first, then the visible rows top-down, no prefetch. A failure is remembered for its binding and never retried
 * automatically; a new page (new handles) or reopening Now Playing asks again. */
#define ART_SLOTS (CAT_PAGE_MAX+4)   /* every row of a full window, the cover, and a little reuse */
/* a full window of rows (20 x 5.3 KiB), the context cover (64 KiB), the square cover (64 KiB) and the full-circle
 * cover (360 x 360 x 4 = 506 KiB, XRGB8888) together, with room to spare: about 1/8 of the UI's ~8 MB */
#define ART_BUDGET (1024u*1024u)
#define ART_FAILED 16
struct art_entry {
    bool used, now, ctx;   /* ctx: the album/playlist cover (300 -> 148), bound like a row to the catalog generation */
    bool baked;            /* the full-circle decode: darkened XRGB8888 in lv_malloc memory (art_bake), not the worker's */
    unsigned side;         /* 42, 148 or 360 (now only: the full-circle decode) */
    char instance[33], image_id[33];
    uint64_t epoch, generation, playback_generation, stamp;
    uint8_t *pixels;
    lv_image_dsc_t dsc;
};
static art_entry art_cache[ART_SLOTS];
static uint64_t art_clock, art_serial;
static struct { bool active, now, ctx; unsigned side; char instance[33], image_id[33]; uint64_t serial, epoch, generation, playback_generation; } art_job;
/* wide: a Now Playing failure covers its playback generation, whatever handle names it later (per decoded side) */
static struct { bool used, now, wide, ctx; unsigned side; char instance[33], image_id[33]; uint64_t epoch, generation, playback_generation; } art_failed[ART_FAILED];
static unsigned art_failed_next;
static char pinned_instance[33];   /* the INFO instance the failure table was last reset for */
static bool art_in_list, art_np, art_home;
/* the full-circle decode Now Playing still shows for the last song's held name (render_playing): kept through its
 * playback's end only while it shows, and never across an instance or epoch; freeing it releases it (art_free) */
static art_entry *art_kept;
static bool art_usable(void) {
    const cat_state *s=&client.state;
    return valid&&client.native_pinned&&client.art_capable&&s->grant_present&&s->art.present;
}
static const cat_art_ref *art_row_ref(unsigned i) {
    const cat_art *a=&client.state.art;
    return art_usable()&&i<CAT_PAGE_MAX&&a->row[i]&&a->rows[i].small?&a->rows[i]:NULL;
}
static const cat_art_ref *art_now_ref(void) {
    const cat_art *a=&client.state.art;
    return art_usable()&&a->has_now&&a->now.large&&a->now_playback_generation==client.state.playback.generation&&!playback_failed()?&a->now:NULL;
}
static art_entry *art_find_row(unsigned i) {
    const cat_art_ref *ref=art_row_ref(i);
    if(!ref) return NULL;
    for(unsigned k=0;k<ART_SLOTS;k++) {
        art_entry *e=&art_cache[k];
        if(e->used&&!e->now&&!e->ctx&&e->epoch==client.state.art.epoch&&e->generation==client.state.generation
           &&!strcmp(e->instance,client.native_instance)&&!strcmp(e->image_id,ref->image_id)) return e;
    }
    return NULL;
}
/* the bound Now Playing cover decoded at side (148 square, 360 full circle) */
static art_entry *art_find_now_side(unsigned side) {
    if(!art_now_ref()) return NULL;
    for(unsigned k=0;k<ART_SLOTS;k++) {
        art_entry *e=&art_cache[k];
        if(e->used&&e->now&&e->side==side&&e->epoch==client.state.art.epoch&&e->playback_generation==client.state.art.now_playback_generation
           &&!strcmp(e->instance,client.native_instance)) return e;
    }
    return NULL;
}
/* Home's 40 px card: the square decode only (the full-circle one is darkened for Now Playing's text) */
static art_entry *art_find_now(void) { return art_find_now_side(148); }
static const art_entry *home_cover_art(void) { return art_find_now(); }
static const uint8_t *home_cover_pixels(const art_entry *e) { return e->pixels; }
/* the stock Home is on the lit glass with Spotify's song on its card: that cover, and nothing else, is fetched while
 * this screen is hidden */
static bool home_cover_wanted(void) { return !visible&&!screen_off&&spotify_home_source()&&screen_current()==SCR_HOME; }
/* the decode Settings asks for: the full-circle look wants the 360 px one */
static unsigned art_now_want(void) { return album_art==ART_CIRCLE?360u:148u; }
/* the open album/playlist's own cover, only the large (300) handle */
static const cat_art_ref *art_context_ref(void) {
    const cat_art *a=&client.state.art;
    return art_usable()&&a->has_context&&a->context.large?&a->context:NULL;
}
static art_entry *art_find_context(void) {
    const cat_art_ref *ref=art_context_ref();
    if(!ref) return NULL;
    for(unsigned k=0;k<ART_SLOTS;k++) {
        art_entry *e=&art_cache[k];
        if(e->used&&e->ctx&&e->epoch==client.state.art.epoch&&e->generation==client.state.generation
           &&!strcmp(e->instance,client.native_instance)&&!strcmp(e->image_id,ref->image_id)) return e;
    }
    return NULL;
}
static bool art_bound(const art_entry *e) {
    if(e==art_find_now_side(148)||e==art_find_now_side(360)||e==art_find_context()) return true;
    for(unsigned i=0;i<CAT_PAGE_MAX;i++) if(e==art_find_row(i)) return true;
    return false;
}
static void art_show(lv_obj_t *image,lv_obj_t *placeholder,art_entry *e) {
    if(!image) return;
    if(e) { if(lv_image_get_src(image)!=&e->dsc) lv_image_set_src(image,&e->dsc); }
    else if(lv_image_get_src(image)) lv_image_set_src(image,NULL);
    hidden(image,!e);if(placeholder) hidden(placeholder,e!=NULL);
}
static void art_free(art_entry *e) {
    for(unsigned i=0;i<CAT_PAGE_MAX;i++) if(row_images[i]&&lv_image_get_src(row_images[i])==&e->dsc) art_show(row_images[i],row_glyphs[i],NULL);
    if(now_image&&lv_image_get_src(now_image)==&e->dsc) art_show(now_image,now_glyph,NULL);
    if(card_image&&lv_image_get_src(card_image)==&e->dsc) art_show(card_image,card_note,NULL);
    if(head_image&&lv_image_get_src(head_image)==&e->dsc) art_show(head_image,head_glyph,NULL);
    if(now_backdrop&&lv_image_get_src(now_backdrop)==&e->dsc) art_show(now_backdrop,NULL,NULL);
    if(e==art_kept) art_kept=NULL;
    lv_image_cache_drop(&e->dsc);
    if(e->baked) lv_free(e->pixels); else spotify_art_free(e->pixels);
    memset(e,0,sizeof *e);
}
static void art_stop(void) { if(art_job.active) spotify_art_cancel(); memset(&art_job,0,sizeof art_job); }
/* sign-out, a lost grant or a new native instance: nothing artwork-related survives */
static void art_forget(void) {
    art_stop();
    for(unsigned k=0;k<ART_SLOTS;k++) if(art_cache[k].used) art_free(&art_cache[k]);
    memset(art_failed,0,sizeof art_failed);art_failed_next=0;
}
static size_t art_bytes(void) {
    size_t total=0;
    for(unsigned k=0;k<ART_SLOTS;k++) if(art_cache[k].used) total+=art_cache[k].dsc.data_size;
    return total;
}
/* entries whose binding can never hold again: another instance or epoch, a revoked page, a past playback */
static void art_prune(void) {
    const cat_state *s=&client.state;
    if(valid&&(!s->grant_present||!client.native_pinned||!client.art_capable)) { art_forget();return; }
    for(unsigned k=0;k<ART_SLOTS;k++) {
        art_entry *e=&art_cache[k];
        if(!e->used) continue;
        bool foreign=strcmp(e->instance,client.native_instance)||(s->art.present&&e->epoch!=s->art.epoch);
        if(e==art_kept&&!foreign) continue;   /* still on the glass with its own song's name */
        bool gone=foreign||(!e->now&&e->generation!=s->generation)
            ||(e->now&&s->art.present&&s->art.has_now&&e->playback_generation!=s->art.now_playback_generation)
            ||(e->now&&s->playback.generation!=e->playback_generation);
        if(gone) art_free(e);
    }
}
static art_entry *art_slot(size_t want) {
    for(;;) {
        art_entry *free_slot=NULL,*oldest=NULL;
        for(unsigned k=0;k<ART_SLOTS;k++) {
            art_entry *e=&art_cache[k];
            if(!e->used) { if(!free_slot) free_slot=e;continue; }
            if(!art_bound(e)&&(!oldest||e->stamp<oldest->stamp)) oldest=e;
        }
        if(free_slot&&art_bytes()+want<=ART_BUDGET) return free_slot;
        if(!oldest) return NULL;
        art_free(oldest);
    }
}
static bool art_failed_match_kind(bool now,bool ctx,unsigned side,const cat_art_ref *ref) {
    const cat_state *s=&client.state;
    for(unsigned k=0;k<ART_FAILED;k++) {
        const typeof(art_failed[0]) *f=&art_failed[k];
        /* a restarted native may reuse epoch and generation counters: the instance tells them apart */
        if(!f->used||f->now!=now||f->ctx!=ctx||(now&&f->side!=side)||f->epoch!=s->art.epoch||strcmp(f->instance,client.native_instance)) continue;
        if(now&&f->wide&&f->playback_generation==s->art.now_playback_generation) return true;
        if(f->generation==s->generation&&!strcmp(f->image_id,ref->image_id)) return true;
    }
    return false;
}
static bool art_failed_match(bool now,const cat_art_ref *ref) { return art_failed_match_kind(now,false,now?148u:0u,ref); }
static void art_fail(bool wide) {
    typeof(art_failed[0]) *f=&art_failed[art_failed_next++%ART_FAILED];
    f->used=true;f->now=art_job.now;f->ctx=art_job.ctx;f->side=art_job.side;f->wide=wide&&art_job.now;f->epoch=art_job.epoch;f->generation=art_job.generation;
    f->playback_generation=art_job.playback_generation;snprintf(f->image_id,sizeof f->image_id,"%s",art_job.image_id);
    snprintf(f->instance,sizeof f->instance,"%s",art_job.instance);
}
/* the job's binding still holds for what this state shows */
static bool art_job_bound(void) {
    const cat_state *s=&client.state;
    if(!art_usable()||strcmp(art_job.instance,client.native_instance)||art_job.epoch!=s->art.epoch) return false;
    if(art_job.now) return art_now_ref()&&s->art.now_playback_generation==art_job.playback_generation;
    if(art_job.generation!=s->generation) return false;
    if(art_job.ctx) { const cat_art_ref *ref=art_context_ref();return ref&&!strcmp(ref->image_id,art_job.image_id); }
    for(unsigned i=0;i<CAT_PAGE_MAX;i++) { const cat_art_ref *ref=art_row_ref(i); if(ref&&!strcmp(ref->image_id,art_job.image_id)) return true; }
    return false;
}
/* Settings' full-circle look darkens the art the way Spotify darkens art under text: an even 40% black scrim, a
 * gradient 50% -> 0 over the top 72 rows (the chevron) and 0 -> 80% from row 150, full by 98 rows down (the title
 * and the transport row). Baked once into the 360 px decode instead of three full-glass overlays blended on every
 * repaint, in LVGL 9.2's own integer arithmetic so the pixels are the ones those overlays drew: the vertical
 * gradient's opacity per row (lv_gradient_color_calculate, range = the box height) and a black fill blended at that
 * opacity onto 8-bit channels (lv_color_24_24_mix: skipped at <= LV_OPA_MIN, black from LV_OPA_MAX, else
 * c * (255 - opa) >> 8), overlay after overlay. Stored as XRGB8888, the display's format: LVGL then copies whole rows
 * (rgb888_image_blend's memcpy path) instead of converting every pixel of the glass on every draw. */
#define SCRIM_TOP_H 72
#define SCRIM_BOTTOM_Y 150
static lv_opa_t art_grad_opa(int32_t row,int32_t range,uint8_t frac0,lv_opa_t opa0,uint8_t frac1,lv_opa_t opa1) {
    int32_t min=(frac0*range)>>8,max=(frac1*range)>>8;
    if(row<=min) return opa0;
    if(row>=max) return opa1;
    lv_opa_t mix=(lv_opa_t)(((row-min)*255)/(max-min)),imix=255-mix;
    return (lv_opa_t)LV_UDIV255(opa1*mix+opa0*imix);
}
static uint8_t art_darken(uint8_t c,lv_opa_t opa) {
    if(opa<=LV_OPA_MIN) return c;
    if(opa>=LV_OPA_MAX) return 0;
    return (uint8_t)(((uint32_t)c*(255-opa))>>8);
}
static uint8_t *art_bake(const uint8_t *bgr) {
    uint8_t *out=lv_malloc((size_t)360*360*4);
    if(!out) return NULL;
    uint8_t lut[256];int last=-1;
    for(int32_t y=0;y<360;y++) {
        lv_opa_t top=y<SCRIM_TOP_H?art_grad_opa(y,SCRIM_TOP_H,0,LV_OPA_50,255,LV_OPA_TRANSP):LV_OPA_TRANSP;
        lv_opa_t bottom=y>=SCRIM_BOTTOM_Y?art_grad_opa(y-SCRIM_BOTTOM_Y,360-SCRIM_BOTTOM_Y,0,LV_OPA_TRANSP,120,LV_OPA_80):LV_OPA_TRANSP;
        /* the table depends only on the two opacities: rows that repeat them (the clear middle, the solid bottom) reuse it */
        if(last!=(top<<8|bottom)) { last=top<<8|bottom;for(unsigned c=0;c<256;c++) lut[c]=art_darken(art_darken(art_darken((uint8_t)c,LV_OPA_40),top),bottom); }
        const uint8_t *in=bgr+(size_t)y*360*3;uint8_t *o=out+(size_t)y*360*4;
        for(unsigned x=0;x<360;x++) { o[x*4]=lut[in[x*3]];o[x*4+1]=lut[in[x*3+1]];o[x*4+2]=lut[in[x*3+2]];o[x*4+3]=0xFF; }
    }
    return out;
}
/* main thread: take the worker's answer; only a still-bound success is stored */
static void art_collect(void) {
    spotify_art_result r;
    while(spotify_art_take(&r)) {
        if(!art_job.active||r.serial!=art_job.serial) { spotify_art_free(r.pixels);continue; }
        art_job.active=false;
        bool circle=art_job.now&&art_job.side==360;
        size_t size=(size_t)r.side*r.side*(circle?4:3);
        art_entry *e=NULL;
        if(r.status==SPOTIFY_ART_DONE&&r.pixels&&r.side==art_job.side&&art_job_bound()&&(e=art_slot(size))) {
            uint8_t *pixels=r.pixels;
            if(circle) {   /* no darkened copy, no full-circle look: this handle failed, the square cover shows */
                pixels=art_bake(r.pixels);spotify_art_free(r.pixels);
                if(!pixels) { art_fail(false);continue; }
            }
            memset(e,0,sizeof *e);
            e->used=true;e->now=art_job.now;e->ctx=art_job.ctx;e->side=art_job.side;e->epoch=art_job.epoch;e->generation=art_job.generation;
            e->playback_generation=art_job.playback_generation;e->stamp=++art_clock;e->pixels=pixels;e->baked=circle;
            snprintf(e->instance,sizeof e->instance,"%s",art_job.instance);snprintf(e->image_id,sizeof e->image_id,"%s",art_job.image_id);
            e->dsc.header.magic=LV_IMAGE_HEADER_MAGIC;e->dsc.header.cf=circle?LV_COLOR_FORMAT_XRGB8888:LV_COLOR_FORMAT_RGB888;
            e->dsc.header.w=e->dsc.header.h=r.side;e->dsc.header.stride=r.side*(circle?4:3);
            e->dsc.data_size=(uint32_t)size;e->dsc.data=pixels;
            continue;
        }
        spotify_art_free(r.pixels);
        if(r.status==SPOTIFY_ART_FAILED) art_fail(true);
        else if(r.status==SPOTIFY_ART_STALE||r.status==SPOTIFY_ART_DONE) art_fail(false);   /* this handle only */
    }
}
static bool art_row_on_screen(unsigned i) {
    lv_area_t row,column;
    if(lv_obj_has_flag(rows[i],LV_OBJ_FLAG_HIDDEN)) return false;
    lv_obj_get_coords(rows[i],&row);lv_obj_get_coords(list,&column);
    return row.y2>=column.y1&&row.y1<=column.y2;
}
static void art_schedule(void) {
    const cat_state *s=&client.state;const cat_art_ref *ref=NULL;
    bool now=false,ctx=false;unsigned index=0,side=42;
    art_prune();
    bool stock=home_cover_wanted();
    if((stock||(visible&&sheet==SHEET_NONE))&&!pending.logout&&art_usable()) {
        if(stock||art_np||art_home) {
            /* Now Playing: the decode Settings wants, and the square one if a full-circle decode failed; Home's card: the
             * square one (the full-circle decode is darkened) */
            ref=art_now_ref();now=true;side=art_np&&!stock?art_now_want():148u;
            if(ref&&art_find_now_side(side)) ref=NULL;
            else if(ref&&art_failed_match_kind(true,false,side,ref)) {
                if(side==360&&!art_find_now_side(148)&&!art_failed_match_kind(true,false,148,ref)) side=148; else ref=NULL;
            }
        }
        else if(art_in_list&&page_current()&&family_ok()) {
            unsigned count=containers()?library()->entry_count:s->count;
            lv_obj_update_layout(list);
            /* the album/playlist cover first while the header shows it */
            const cat_art_ref *c=head_cover_wanted()?art_context_ref():NULL;
            if(c&&!art_find_context()&&!art_failed_match_kind(false,true,0,c)) { ref=c;ctx=true;side=148;index=count; }
            for(;index<count&&index<CAT_PAGE_MAX;index++) {
                const cat_art_ref *r=art_row_ref(index);
                if(r&&art_row_on_screen(index)&&!art_find_row(index)&&!art_failed_match(false,r)) { ref=r;break; }
            }
        }
    }
    if(!ref) { art_stop();return; }
    if(art_job.active&&art_job.now==now&&art_job.ctx==ctx&&art_job.side==side&&!strcmp(art_job.image_id,ref->image_id)&&art_job.generation==s->generation
       &&art_job.epoch==s->art.epoch&&!strcmp(art_job.instance,client.native_instance)) return;
    spotify_art_job job;memset(&job,0,sizeof job);
    job.serial=++art_serial;job.size=side==360?360:side==148?300:64;job.generation=s->generation;job.epoch=s->art.epoch;
    job.native_inode=client.native_inode;job.native_device=client.native_device;
    snprintf(job.socket,sizeof job.socket,"%s",socket_path());snprintf(job.instance,sizeof job.instance,"%s",client.native_instance);
    snprintf(job.image_id,sizeof job.image_id,"%s",ref->image_id);
    memset(&art_job,0,sizeof art_job);
    art_job.active=true;art_job.now=now;art_job.ctx=ctx;art_job.side=side;art_job.serial=job.serial;art_job.epoch=job.epoch;art_job.generation=job.generation;
    art_job.playback_generation=now?s->art.now_playback_generation:0;
    snprintf(art_job.instance,sizeof art_job.instance,"%s",job.instance);snprintf(art_job.image_id,sizeof art_job.image_id,"%s",job.image_id);
    if(!spotify_art_submit(&job)) { art_fail(true);memset(&art_job,0,sizeof art_job);return; }
    if(timer) lv_timer_set_period(timer,100);   /* pick the answer up promptly; the next reply sets its own period */
}
static void art_scrolled(lv_event_t *event) { (void)event;art_schedule(); }
/* the column's edges fade into the black canvas instead of cutting a row in half, each only while more content lies
 * past it (so the title and the last button are never dimmed) */
static void fades_update(void) {
    bool in_list=list&&!lv_obj_has_flag(list,LV_OBJ_FLAG_HIDDEN);
    if(in_list) lv_obj_update_layout(list);
    hidden(fade_bottom,!in_list||lv_obj_get_scroll_bottom(list)<=4);hidden(fade_top,!in_list||lv_obj_get_scroll_y(list)<=4);
}
static void list_scrolling(lv_event_t *event) { (void)event;fades_update(); }

