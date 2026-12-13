/* SPDX-License-Identifier: GPL-3.0-or-later */
/* The README screenshots: the real spotify_catalog.c screens at the default font size, driven through the geometry
 * test's scripted cat_* seam. PHYSICALLY CIRCULAR GLASS, NOT SQUARE: frames are glass-masked like the test's.
 * The names are placeholders made up for these pictures (searched for on 13 December 2026: no music act by any of the
 * artist names) and every cover is drawn below; nothing here comes from a device, an account or Spotify.
 *   make -C ui/tests/spotify showcase OUT=$PWD/build/ui-tests && python3 scripts/readme-shots.py
 * The layout rules are geometry_test.c's job. This only has to reach each screen; it fails when a step of its
 * script stops working (a control it taps is gone, the service is asked something else), so it cannot silently draw
 * the wrong picture after the screen changes. */
#define main geometry_main
#include "geometry_test.c"
#undef main

static const struct { const char *title, *artist; } SONGS[] = {
    { "Slow Orbit", "Ottoline Brack" }, { "Night Bus Home", "The Velour Hours" }, { "Lantern Weather", "Mirelle Okonta" },
    { "Marigold Static", "Haldane Quay" }, { "Saltwater Radio", "Quillfeather" }, { "Porchlight Hours", "Juno Vellacourt" },
    { "Quiet Machines", "Quillfeather" }, { "Half Past Blue", "Wren Castellane" },
};
static const struct { const char *title, *artist; } ALBUMS[] = {
    { "Lowlight Almanac", "Ottoline Brack" }, { "Tidewater", "The Velour Hours" }, { "Field Notes", "Mirelle Okonta" },
    { "Afterglow Club", "Quillfeather" }, { "Harbor Arithmetic", "Haldane Quay" },
};
#define COUNT(a) (sizeof(a) / sizeof *(a))

/* A drawn cover: a two-colour wash with one flat shape. n picks both. B,G,R like spotify_art's pixels. */
static uint8_t *cover(unsigned side, unsigned n) {
    static const uint8_t WASH[][9] = {   /* top r,g,b, bottom r,g,b, shape r,g,b */
        { 58, 28, 94, 242, 122, 76, 255, 214, 150 },  { 12, 52, 84, 34, 148, 152, 222, 244, 236 },
        { 148, 30, 62, 244, 168, 92, 252, 232, 196 }, { 24, 30, 58, 92, 74, 168, 238, 168, 204 },
        { 20, 72, 60, 186, 204, 96, 246, 240, 200 },  { 196, 78, 40, 250, 196, 104, 60, 30, 70 },
        { 30, 34, 44, 96, 110, 132, 240, 96, 84 },    { 22, 40, 110, 110, 170, 240, 250, 250, 255 },
    };
    const uint8_t *w = WASH[n % COUNT(WASH)];
    uint8_t *p = malloc((size_t)side * side * 3);
    for(unsigned y = 0; y < side; y++) for(unsigned x = 0; x < side; x++) {
        double u = (x + .5) / side, v = (y + .5) / side, t = 0.25 * u + 0.75 * v, shape = 0;
        double c[3] = { w[0] + (w[3] - w[0]) * t, w[1] + (w[4] - w[1]) * t, w[2] + (w[5] - w[2]) * t };
        switch(n % 4) {
        case 0: { double d = hypot(u - .5, v - .46); shape = d < .24 ? 1 : d < .26 ? (.26 - d) / .02 : 0; if(v > .64) shape *= ((int)((v - .64) * 28) & 1) ? 0 : .8; } break;   /* a setting sun */
        case 1: { double d = hypot(u - .5, v - .5); shape = d < .42 && ((int)(d * 18) & 1) ? .85 : 0; } break;                                                                    /* rings */
        case 2: { double d = hypot(u - 1.0, v - 1.0); shape = d < .78 ? .9 : 0; if(hypot(u - .26, v - .26) < .09) shape = 1; } break;                                             /* a quarter moon and a dot */
        default: shape = v > .34 && v < .78 && ((int)((u + v * .6) * 9) & 1) ? .8 : 0; break;                                                                                       /* a striped band */
        }
        uint8_t *q = p + ((size_t)y * side + x) * 3;
        for(int k = 0; k < 3; k++) q[2 - k] = (uint8_t)(c[k] + (w[6 + k] - c[k]) * shape);
    }
    return p;
}
/* answer every artwork request the screen makes with the cover its handle names */
static void draw_art(void) {
    for(int guard = 0; guard < 64 && art_job.active; guard++) {
        unsigned n = (unsigned)strtoul(art_job.image_id + 24, NULL, 16);   /* art_id(): the number in hex */
        art_sent_count = 0;
        answer(SPOTIFY_ART_DONE, art_job.side, cover(art_job.side, n)); render();
    }
}
static int shots;
static void shot(const char *name) { render(); lv_obj_update_layout(screen); write_frame(name); shots++; }
/* a tap on something the screen is not showing would draw a different picture than the one named */
static void tap(lv_obj_t *o, const char *what) { CHECK(o && shown(o) && !lv_obj_has_state(o, LV_STATE_DISABLED), "%s is not there to tap", what); if(o) click(o); }
static void songs(cat_state *s, unsigned count, unsigned first) {
    s->count = count;
    for(unsigned i = 0; i < count; i++) {
        snprintf(s->tracks[i].uri, sizeof s->tracks[i].uri, "spotify:track:%022u", first + i);
        snprintf(s->tracks[i].title, sizeof s->tracks[i].title, "%s", SONGS[(first + i) % COUNT(SONGS)].title);
        snprintf(s->tracks[i].artist, sizeof s->tracks[i].artist, "%s", SONGS[(first + i) % COUNT(SONGS)].artist);
    }
}
static void covers(cat_state *s, uint64_t epoch, unsigned first, uint64_t now_generation, unsigned now) {
    with_art(s, epoch, first, -1, now_generation, now);
}
static cat_queue playing(unsigned song, bool saved) {
    cat_queue q = qview("liked", 41, SONGS[song].title, true, true, false, true);
    snprintf(q.artist, sizeof q.artist, "%s", SONGS[song].artist); q.has_saved = true; q.saved = saved; q.shuffle = true;
    return q;
}
static void settle(const cat_state *s, const cat_queue *q) { qpoll(s, q, false); draw_art(); }

int main(void) {
    setvbuf(stdout, NULL, _IONBF, 0);
    lv_init(); lv_tick_set_cb(tick_ms);
    lv_display_t *d = lv_display_create(360, 360);
    static uint8_t buf[360 * 360 * 4] __attribute__((aligned(64)));
    lv_display_set_buffers(d, buf, NULL, sizeof buf, LV_DISPLAY_RENDER_MODE_DIRECT);
    lv_display_set_flush_cb(d, flush);
    screen = lv_screen_active(); mkdir("frames", 0700);
    font_size_setting = 1;
    fake_art = fake_queue_cap = fake_v8 = fake_filter = true; fake_page = 20;
    spotify_catalog_create(screen); spotify_catalog_visibility(true);
    respond(1, true, false, NULL, NULL);   /* INFO */

    /* sign-in: the code to type on a phone */
    cat_state out = base_state(); out.grant_present = false; snprintf(out.phase, sizeof out.phase, "signed_out");
    snprintf(out.authorization.phase, sizeof out.authorization.phase, "idle");
    respond(1, true, false, NULL, &out); tap(sign_in, "Sign in");
    cat_state pair = out; snprintf(pair.phase, sizeof pair.phase, "awaiting_user"); snprintf(pair.authorization.phase, sizeof pair.authorization.phase, "awaiting_user");
    pair.authorization.id = 5; pair.authorization.cancelable = true; pair.authorization.remaining_ms = 200000;
    snprintf(pair.authorization.phone_url, sizeof pair.authorization.phone_url, "https://www.spotify.com/pair");
    respond(1, true, true, NULL, &pair); respond(1, true, false, NULL, NULL);
    shot("pair");

    /* signed in, a song playing: Home */
    cat_queue none = qview("none", 0, NULL, false, false, false, false);
    cat_state idle = base_state(); with_tracks(&idle, 20, 0, true, NULL); songs(&idle, 20, 0);
    settle(&idle, &none); settle(&idle, &none);
    cat_state play = idle; playback(&play, "playing", 41, true); covers(&play, 3, 0x100, 41, 0x100);
    play.playback.has_position = true; play.playback.position_ms = 83000; play.playback.has_duration = true; play.playback.duration_ms = 225000;
    cat_queue q = playing(0, true);
    forget_now(); view = VIEW_HOME; settle(&play, &q); settle(&play, &q);
    shot("home");

    /* Liked Songs with covers */
    tap(home_liked, "Liked Songs"); respond(1, true, true, NULL, &play); settle(&play, &q); settle(&play, &q);
    shot("liked");

    /* Now Playing: the square cover, then the cover over the whole glass */
    playing_return = VIEW_LIST; view = VIEW_PLAYING; render(); settle(&play, &q); settle(&play, &q);
    shot("now-square");
    album_art = ART_CIRCLE; render(); draw_art(); settle(&play, &q);
    shot("now");

    /* lyrics, the sung line in the middle */
    tap(lyrics_button, "the lyrics button");
    cat_lyrics *ly = &client.lyrics; memset(ly, 0, sizeof *ly); ly->present = true; ly->generation = 41;
    snprintf(ly->instance, sizeof ly->instance, "%s", client.native_instance);
    ly->phase = CAT_LYRICS_AVAILABLE; ly->synced = true; ly->total = ly->count = 3;
    const char *words[3] = { "We keep a slow orbit", "around the kitchen light", "until the morning lands" };
    uint64_t starts[3] = { 0, 80000, 90000 };
    for(int i = 0; i < 3; i++) { ly->lines[i].has_start = true; ly->lines[i].start_ms = starts[i]; snprintf(ly->lines[i].text, sizeof ly->lines[i].text, "%s", words[i]); }
    lyrics_anim = false; lyr.current = -1;
    respond(1, true, false, NULL, NULL);
    shot("lyrics");
    spotify_catalog_back(); album_art = ART_SQUARE; render(); settle(&play, &q);

    /* Albums, then one album */
    view = VIEW_HOME; render(); tap(home_albums, "Albums");
    cat_state albums = play; with_library(&albums, "albums", "Albums", COUNT(ALBUMS), 0, false, false);
    for(unsigned i = 0; i < COUNT(ALBUMS); i++) {
        snprintf(albums.library.entries[i].title, sizeof albums.library.entries[i].title, "%s", ALBUMS[i].title);
        snprintf(albums.library.entries[i].artist, sizeof albums.library.entries[i].artist, "%s", ALBUMS[i].artist);
    }
    playback(&albums, "playing", 41, true); albums.playback = play.playback; covers(&albums, 4, 0x200, 41, 0x100);
    respond(1, true, true, NULL, &albums); settle(&albums, &q); settle(&albums, &q);
    tap(rows[0], "the first album");
    cat_state album = albums; with_library(&album, "album", ALBUMS[0].title, 5, 0, false, true); songs(&album, 5, 0);
    for(unsigned i = 0; i < 5; i++) snprintf(album.tracks[i].artist, sizeof album.tracks[i].artist, "%s", ALBUMS[0].artist);
    album.playback = play.playback; covers(&album, 5, 0x200, 41, 0x100);
    album.art.has_context = true; album.art.context.large = true; art_id(album.art.context.image_id, 0x200);
    for(unsigned i = 0; i < 5; i++) album.art.row[i] = false;
    respond(1, true, true, NULL, &album); settle(&album, &q); settle(&album, &q);
    shot("album");

    /* Search: typing on the round keyboard */
    view = VIEW_HOME; render(); tap(home_search, "Search"); type("quillfeathe"); tap(key_of('r'), "the r key"); lv_obj_add_state(key_of('r'), LV_STATE_PRESSED);
    shot("keyboard");
    CHECK(!strcmp(kb_value, "quillfeather"), "the keyboard typed \"%s\"", kb_value);

    printf("showcase: %d frames, %d script checks, %d failures\n", shots, checks, failures);
    return failures ? 1 : 0;
}
