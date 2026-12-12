/* SPDX-License-Identifier: GPL-3.0-or-later */
/* Host test of overlay/catalog_ipc.c: the optional state.library member and the library requests.
 * Replies follow native enrollment.rs serialization (State field order, reply() envelope,
 * library_browser.rs View/EntryView) at each producer transition: admission (library_loading, last
 * window kept), success, fixed library error (window kept), Search/Liked/Logout (library dropped).
 * Requests go to a private listening socket in a 0700 temporary directory; nothing else is touched.
 * Titles are synthetic. */
#include "catalog_ipc.c"
#include <stdlib.h>
#include <sys/socket.h>
#include <signal.h>

static int failures, checks;
#define CHECK(cond, ...) do { checks++; if(!(cond)) { failures++; printf("FAIL %s:%d: ", __FILE__, __LINE__); printf(__VA_ARGS__); printf("\n"); } } while(0)

static const char *TRACKS5="[{\"uri\":\"spotify:track:0000000000000000000001\",\"title\":\"Track One\",\"artist\":\"Artist A\"},"
    "{\"uri\":\"spotify:track:0000000000000000000002\",\"title\":\"Track Two\",\"artist\":\"Artist B\"},"
    "{\"uri\":\"spotify:track:0000000000000000000003\",\"title\":\"Track \\u00e9 Three\",\"artist\":\"Artist C\"},"
    "{\"uri\":\"spotify:track:0000000000000000000004\",\"title\":\"Track Four\",\"artist\":\"Artist D\"},"
    "{\"uri\":\"spotify:track:0000000000000000000005\",\"title\":\"Track Five\",\"artist\":\"Artist E\"}]";
static const char *PLAYBACK="{\"phase\":\"idle\",\"generation\":3,\"pcm_samples\":0,\"pcm_nonzero\":0,\"sink_running\":false,\"failed\":false,\"control_pending\":false,\"load_pending\":false,\"join_complete\":false}";
static const char *AUTH="{\"id\":0,\"phase\":\"complete\",\"phone_url\":\"\",\"remaining_ms\":0,\"cancelable\":false,\"step\":\"playback\"}";

typedef struct {
    const char *phase, *query, *tracks, *error, *library;
    bool busy, has_more, paging, accepted;
    unsigned offset; unsigned long long generation;
    const char *art;            /* optional state.art member, inserted first (native Value maps are key-sorted) */
    const char *playback;       /* optional replacement playback object */
} fixture;
static char json[CAT_RESPONSE_MAX+1];
static int build(const fixture *f) {
    char error[64]; snprintf(error, sizeof error, f->error ? "\"%s\"" : "null", f->error ? f->error : "");
    char library[16000] = "", art[4096] = "";
    if(f->library) snprintf(library, sizeof library, ",\"library\":%s", f->library);
    if(f->art) snprintf(art, sizeof art, "\"art\":%s,", f->art);
    return snprintf(json, sizeof json,
        "{\"v\":7,\"ok\":true,\"accepted\":%s,\"error\":null,\"state\":{%s\"grant_present\":true,\"authorization\":%s,"
        "\"phase\":\"%s\",\"busy\":%s,\"generation\":%llu,\"query\":\"%s\",\"offset\":%u,\"tracks\":%s,\"has_more\":%s,"
        "\"error\":%s,\"load_queued\":false,\"paging_qualified\":%s,\"native_next_link_body_validated\":false%s,\"playback\":%s}}",
        f->accepted ? "true" : "false", art, AUTH, f->phase, f->busy ? "true" : "false", f->generation ? f->generation : 10,
        f->query ? f->query : "", f->offset, f->tracks ? f->tracks : "[]", f->has_more ? "true" : "false", error,
        f->paging ? "true" : "false", library, f->playback ? f->playback : PLAYBACK);
}
static int parse(cat_client *c, cat_command command, const fixture *f) {
    int n = build(f); c->command = command;
    return cat_parse(c, json, (size_t)n);
}
static const char *ALBUMS2="{\"view\":\"albums\",\"title\":\"Albums\",\"entries\":[{\"title\":\"Album \\\"Quoted\\\" One\",\"artist\":\"Band A\",\"kind\":\"album\"},"
    "{\"title\":\"Album Two\",\"artist\":\"Band B\",\"kind\":\"album\"}],\"can_previous\":false,\"can_back\":false,\"scanning\":false}";
static const char *PLAYLISTS1="{\"view\":\"playlists\",\"title\":\"Playlists\",\"entries\":[{\"title\":\"Playlist\",\"artist\":\"\",\"kind\":\"playlist\"}],\"can_previous\":true,\"can_back\":false,\"scanning\":false}";
static const char *ALBUM_CONTEXT="{\"view\":\"album\",\"title\":\"Album Two\",\"entries\":[],\"can_previous\":true,\"can_back\":true,\"scanning\":false}";
static const char *SCANNING="{\"view\":\"albums\",\"title\":\"Albums\",\"entries\":[],\"can_previous\":true,\"can_back\":false,\"scanning\":true}";

static void parser_cases(void) {
    cat_client c; cat_init(&c);
    /* existing Liked/Search shapes are unchanged */
    fixture liked = { "ready", NULL, TRACKS5, NULL, NULL, false, true, true, false, 5, 12 };
    CHECK(parse(&c, CAT_STATUS, &liked) == 0 && !c.state.library.present && c.state.count == 5 && c.state.offset == 5, "qualified Liked window");
    CHECK(!strcmp(c.state.tracks[2].title, "Track \xc3\xa9 Three"), "UTF-8 escape decoded");
    fixture unqualified = liked; unqualified.paging = false;
    CHECK(parse(&c, CAT_STATUS, &unqualified) < 0, "offset/more without paging still refused outside the library");
    fixture searching = { "searching", "x", TRACKS5, NULL, NULL, true, false, false, true, 0, 13 };
    CHECK(parse(&c, CAT_SEARCH, &searching) < 0, "a search in progress still carries no rows");
    fixture other_error = { "error", NULL, TRACKS5, "operation_failed", NULL, false, false, false, false, 0, 13 };
    CHECK(parse(&c, CAT_STATUS, &other_error) < 0, "a non-library error still carries no rows");

    /* admission from a Liked window: library_loading keeps tracks/offset/more, generation +1, paging off */
    fixture from_liked = { "library_loading", NULL, TRACKS5, NULL, NULL, true, true, false, true, 10, 13 };
    CHECK(parse(&c, CAT_LIBRARY_ALBUMS, &from_liked) == 0 && c.accepted && !c.state.library.present && c.state.busy, "admission keeps the Liked window");
    /* success: an albums root */
    fixture root = { "ready", NULL, "[]", NULL, ALBUMS2, false, true, false, false, 0, 13 };
    CHECK(parse(&c, CAT_STATUS, &root) == 0 && c.state.library.present && c.state.library.entry_count == 2
          && !strcmp(c.state.library.view, "albums") && !strcmp(c.state.library.entries[0].title, "Album \"Quoted\" One")
          && !strcmp(c.state.library.entries[1].artist, "Band B") && c.state.count == 0 && c.state.has_more, "albums root parsed");
    fixture playlists = { "ready", NULL, "[]", NULL, PLAYLISTS1, false, false, false, false, 5, 14 };
    CHECK(parse(&c, CAT_STATUS, &playlists) == 0 && c.state.library.can_previous && !c.state.library.entries[0].artist[0], "playlists root with empty artist");
    /* an album context: tracks, no entries, Back available */
    fixture context = { "ready", NULL, TRACKS5, NULL, ALBUM_CONTEXT, false, false, false, false, 5, 15 };
    CHECK(parse(&c, CAT_STATUS, &context) == 0 && c.state.count == 5 && c.state.library.can_back && !strcmp(c.state.library.title, "Album Two"), "album context parsed");
    /* loading and failing keep the last good window */
    fixture loading = context; loading.phase = "library_loading"; loading.busy = true; loading.accepted = true; loading.generation = 16;
    CHECK(parse(&c, CAT_LIBRARY_NEXT, &loading) == 0 && c.state.library.present && c.state.busy, "loading keeps the context window");
    fixture failed = context; failed.phase = "error"; failed.error = "library_unavailable"; failed.generation = 16;
    CHECK(parse(&c, CAT_STATUS, &failed) == 0 && c.state.count == 5 && !strcmp(c.state.error, "library_unavailable"), "library error keeps the window");
    fixture failed_root = from_liked; failed_root.phase = "error"; failed_root.busy = false; failed_root.error = "library_changed"; failed_root.accepted = false;
    CHECK(parse(&c, CAT_STATUS, &failed_root) == 0 && !c.state.library.present, "first library failure keeps the Liked rows");
    fixture busy_error = failed; busy_error.busy = true;
    CHECK(parse(&c, CAT_STATUS, &busy_error) < 0, "an error is never busy");
    /* empty scanning window: more is still coming */
    fixture scan = { "ready", NULL, "[]", NULL, SCANNING, false, true, false, false, 5, 17 };
    CHECK(parse(&c, CAT_STATUS, &scan) == 0 && c.state.library.scanning && c.state.library.entry_count == 0, "scanning window");
    fixture scan_end = scan; scan_end.has_more = false;
    CHECK(parse(&c, CAT_STATUS, &scan_end) < 0, "scanning without more refused");

    /* producer invariants that keep views honest */
    fixture box_tracks = root; box_tracks.tracks = TRACKS5;
    CHECK(parse(&c, CAT_STATUS, &box_tracks) < 0, "a root carries no tracks");
    fixture context_entries = context; context_entries.library = "{\"view\":\"album\",\"title\":\"A\",\"entries\":[{\"title\":\"x\",\"artist\":\"\",\"kind\":\"album\"}],\"can_previous\":false,\"can_back\":true,\"scanning\":false}";
    CHECK(parse(&c, CAT_STATUS, &context_entries) < 0, "a context carries no entries");
    fixture wrong_kind = root; wrong_kind.library = "{\"view\":\"albums\",\"title\":\"Albums\",\"entries\":[{\"title\":\"x\",\"artist\":\"\",\"kind\":\"playlist\"}],\"can_previous\":false,\"can_back\":false,\"scanning\":false}";
    CHECK(parse(&c, CAT_STATUS, &wrong_kind) < 0, "entry kind matches its root");
    fixture paging = root; paging.paging = true; paging.has_more = false;
    CHECK(parse(&c, CAT_STATUS, &paging) < 0, "library never claims search/collection paging");
    fixture query = root; query.query = "abc";
    CHECK(parse(&c, CAT_STATUS, &query) < 0, "library clears the query");
    fixture view = root; view.library = "{\"view\":\"unknown\",\"title\":\"A\",\"entries\":[],\"can_previous\":false,\"can_back\":false,\"scanning\":false}";
    CHECK(parse(&c, CAT_STATUS, &view) < 0, "unknown view refused");
    fixture extra = root; extra.library = "{\"view\":\"albums\",\"title\":\"A\",\"entries\":[],\"can_previous\":false,\"can_back\":false,\"scanning\":false,\"uri\":\"x\"}";
    CHECK(parse(&c, CAT_STATUS, &extra) < 0, "no extra library field (no URI or cursor)");
    fixture six = root; six.library = "{\"view\":\"albums\",\"title\":\"A\",\"entries\":[{\"title\":\"1\",\"artist\":\"\",\"kind\":\"album\"},{\"title\":\"2\",\"artist\":\"\",\"kind\":\"album\"},"
        "{\"title\":\"3\",\"artist\":\"\",\"kind\":\"album\"},{\"title\":\"4\",\"artist\":\"\",\"kind\":\"album\"},{\"title\":\"5\",\"artist\":\"\",\"kind\":\"album\"},{\"title\":\"6\",\"artist\":\"\",\"kind\":\"album\"}],"
        "\"can_previous\":false,\"can_back\":false,\"scanning\":false}";
    CHECK(parse(&c, CAT_STATUS, &six) < 0, "at most five entries");
    /* a fifteenth state field that is not "library" is refused */
    int n = build(&liked); char *at = strstr(json, ",\"playback\""); char swapped[8192];
    snprintf(swapped, sizeof swapped, "%.*s,\"capabilities\":{}%s", (int)(at - json), json, at);
    c.command = CAT_STATUS; CHECK(cat_parse(&c, swapped, strlen(swapped)) < 0, "unknown state field refused"); (void)n;
    /* a root with five full-length escaped titles still fits the token budget */
    char big[2048] = "{\"view\":\"playlists\",\"title\":\"Playlists\",\"entries\":["; char title[129]; memset(title, 'w', 128); title[128] = 0;
    for(int i = 0; i < 5; i++) { char e[300]; snprintf(e, sizeof e, "%s{\"title\":\"%s\",\"artist\":\"\",\"kind\":\"playlist\"}", i ? "," : "", title); strcat(big, e); }
    strcat(big, "],\"can_previous\":false,\"can_back\":false,\"scanning\":false}");
    fixture full = root; full.library = big;
    CHECK(parse(&c, CAT_STATUS, &full) == 0 && c.state.library.entry_count == 5 && strlen(c.state.library.entries[4].title) == 128, "five 128-byte titles");
}

/* ---------------- requests ---------------- */
/* path fits sun_path (104 macOS, 108 Linux): never truncated into another socket's path */
static char dir[64], path[sizeof ((struct sockaddr_un *)0)->sun_path]; static int listener = -1;
static void serve(void) {
    snprintf(dir, sizeof dir, "/tmp/disc-libtest-XXXXXX"); if(!mkdtemp(dir)) { perror("mkdtemp"); exit(2); }
    chmod(dir, 0700); snprintf(path, sizeof path, "%s/catalog.sock", dir);
    listener = socket(AF_UNIX, SOCK_STREAM, 0); struct sockaddr_un a = { 0 }; a.sun_family = AF_UNIX; snprintf(a.sun_path, sizeof a.sun_path, "%s", path);
    if(bind(listener, (struct sockaddr *)&a, sizeof a) || listen(listener, 8) || chmod(path, 0600)) { perror("socket"); exit(2); }
}
static void pinned(cat_client *c, const fixture *f) {
    cat_init(c); CHECK(parse(c, f->accepted ? CAT_LIBRARY_NEXT : CAT_STATUS, f) == 0, "fixture parses");
    struct stat st; stat(path, &st);
    c->native_pinned = true; snprintf(c->native_instance, sizeof c->native_instance, "0123456789abcdef0123456789abcdef");
    c->native_inode = (uint64_t)st.st_ino; c->native_device = (uint64_t)st.st_dev;
}
static void expect(const fixture *f, cat_command command, uint64_t generation, unsigned index, const char *want) {
    cat_client c; pinned(&c, f);
    int r = cat_begin_library(&c, path, command, c.native_instance, generation, index, 1000);
    if(want) CHECK(r == 0 && !strncmp(c.request, want, c.request_len) && strlen(want) == c.request_len, "request %d: got \"%.*s\"", command, (int)c.request_len, c.request);
    else CHECK(r < 0 && !c.native_pinned && !cat_busy(&c), "request %d refused before sending", command);
    cat_cancel(&c);
}
static void request_cases(void) {
    serve();
    fixture root = { "ready", NULL, "[]", NULL, ALBUMS2, false, true, false, false, 0, 13 };
    fixture context = { "ready", NULL, TRACKS5, NULL, ALBUM_CONTEXT, false, false, false, false, 5, 15 };
    fixture liked = { "ready", NULL, TRACKS5, NULL, NULL, false, true, true, false, 5, 12 };
    expect(&liked, CAT_LIBRARY_PLAYLISTS, 12, 0, "{\"v\":7,\"command\":\"library_playlists\",\"instance_id\":\"0123456789abcdef0123456789abcdef\",\"generation\":12}\n");
    expect(&liked, CAT_LIBRARY_ALBUMS, 12, 0, "{\"v\":7,\"command\":\"library_albums\",\"instance_id\":\"0123456789abcdef0123456789abcdef\",\"generation\":12}\n");
    expect(&liked, CAT_LIBRARY_ALBUMS, 11, 0, NULL);                       /* stale catalog generation */
    expect(&root, CAT_LIBRARY_OPEN, 13, 1, "{\"v\":7,\"command\":\"library_open\",\"instance_id\":\"0123456789abcdef0123456789abcdef\",\"generation\":13,\"index\":1}\n");
    expect(&root, CAT_LIBRARY_OPEN, 13, 2, NULL);                          /* no third entry */
    expect(&root, CAT_LIBRARY_NEXT, 13, 0, "{\"v\":7,\"command\":\"library_next\",\"instance_id\":\"0123456789abcdef0123456789abcdef\",\"generation\":13}\n");
    expect(&root, CAT_LIBRARY_PREVIOUS, 13, 0, NULL);                      /* first window */
    expect(&root, CAT_LIBRARY_BACK, 13, 0, NULL);                          /* a root has no parent */
    expect(&liked, CAT_LIBRARY_NEXT, 12, 0, NULL);                         /* no library view */
    expect(&context, CAT_LIBRARY_OPEN, 15, 0, NULL);                       /* a context opens nothing */
    expect(&context, CAT_LIBRARY_PREVIOUS, 15, 0, "{\"v\":7,\"command\":\"library_previous\",\"instance_id\":\"0123456789abcdef0123456789abcdef\",\"generation\":15}\n");
    expect(&context, CAT_LIBRARY_BACK, 15, 0, "{\"v\":7,\"command\":\"library_back\",\"instance_id\":\"0123456789abcdef0123456789abcdef\",\"generation\":15}\n");
    expect(&context, CAT_LIBRARY_NEXT, 15, 0, NULL);                       /* terminal context */
    fixture failed = context; failed.phase = "error"; failed.error = "library_unavailable";
    expect(&failed, CAT_LIBRARY_BACK, 15, 0, "{\"v\":7,\"command\":\"library_back\",\"instance_id\":\"0123456789abcdef0123456789abcdef\",\"generation\":15}\n");
    fixture loading = context; loading.phase = "library_loading"; loading.busy = true; loading.accepted = true;
    expect(&loading, CAT_LIBRARY_BACK, 15, 0, NULL);                       /* busy */
    cat_client c; pinned(&c, &root);
    CHECK(cat_begin_library(&c, path, CAT_LIBRARY_ALBUMS, "fedcba9876543210fedcba9876543210", 13, 0, 1000) < 0, "other instance refused");
    pinned(&c, &root);
    CHECK(cat_begin_library(&c, path, CAT_SEARCH, c.native_instance, 13, 0, 1000) < 0, "non-library command refused");
    CHECK(cat_begin(&c, path, CAT_LIBRARY_ALBUMS, NULL, 0, 13, 0, 1000) < 0, "library commands only through cat_begin_library");
    close(listener); unlink(path); rmdir(dir);
}


/* ---------------- artwork (spotify-art/README.md, artwork.rs, integration.patch) ---------------- */
#define INST "0123456789abcdef0123456789abcdef"
#define IMG_A "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
#define IMG_B "0123456789abcdef0123456789abcdee"
#define IMG_N "fedcba9876543210fedcba9876543210"
static int parse_raw(cat_client *c, cat_command command, const char *raw) { c->command = command; return cat_parse(c, raw, strlen(raw)); }
static const char *INFO_LEGACY = "{\"v\":7,\"ok\":true,\"accepted\":false,\"error\":null,\"info\":{\"backend\":\"native\",\"client_id\":\"65b708073fc0480ea92a077233ca87bd\",\"instance_id\":\"" INST "\",\"pairing_url\":\"https://accounts.spotify.com/pair\"}}";
static void info_cases(void) {
    cat_client c; cat_init(&c);
    CHECK(parse_raw(&c, CAT_INFO, INFO_LEGACY) == 0 && c.native_pinned && !c.art_capable, "legacy four-field INFO: pinned, no art");
    const char *art1 = "{\"v\":7,\"ok\":true,\"accepted\":false,\"error\":null,\"info\":{\"backend\":\"native\",\"capabilities\":{\"art\":1},\"client_id\":\"65b708073fc0480ea92a077233ca87bd\",\"instance_id\":\"" INST "\",\"pairing_url\":\"https://accounts.spotify.com/pair\"}}";
    cat_init(&c); CHECK(parse_raw(&c, CAT_INFO, art1) == 0 && c.native_pinned && c.art_capable, "capabilities.art=1 advertises art");
    const char *bad[] = {
        "{\"v\":7,\"ok\":true,\"accepted\":false,\"error\":null,\"info\":{\"backend\":\"native\",\"capabilities\":{\"art\":0},\"client_id\":\"65b708073fc0480ea92a077233ca87bd\",\"instance_id\":\"" INST "\",\"pairing_url\":\"https://accounts.spotify.com/pair\"}}",
        "{\"v\":7,\"ok\":true,\"accepted\":false,\"error\":null,\"info\":{\"backend\":\"native\",\"capabilities\":{\"art\":1,\"x\":1},\"client_id\":\"65b708073fc0480ea92a077233ca87bd\",\"instance_id\":\"" INST "\",\"pairing_url\":\"https://accounts.spotify.com/pair\"}}",
        "{\"v\":7,\"ok\":true,\"accepted\":false,\"error\":null,\"info\":{\"backend\":\"native\",\"capabilities\":{},\"client_id\":\"65b708073fc0480ea92a077233ca87bd\",\"instance_id\":\"" INST "\",\"pairing_url\":\"https://accounts.spotify.com/pair\"}}",
        "{\"v\":7,\"ok\":true,\"accepted\":false,\"error\":null,\"info\":{\"backend\":\"native\",\"capabilities\":{\"art\":true},\"client_id\":\"65b708073fc0480ea92a077233ca87bd\",\"instance_id\":\"" INST "\",\"pairing_url\":\"https://accounts.spotify.com/pair\"}}",
        "{\"v\":7,\"ok\":true,\"accepted\":false,\"error\":null,\"info\":{\"backend\":\"native\",\"art\":1,\"client_id\":\"65b708073fc0480ea92a077233ca87bd\",\"instance_id\":\"" INST "\",\"pairing_url\":\"https://accounts.spotify.com/pair\"}}",
        "{\"v\":7,\"ok\":true,\"accepted\":false,\"error\":null,\"info\":{\"backend\":\"native\",\"capabilities\":{\"art\":1},\"client_id\":\"65b708073fc0480ea92a077233ca87bd\",\"instance_id\":\"" INST "\",\"pairing_url\":\"https://accounts.spotify.com/pair\",\"x\":1}}" };
    for(unsigned i = 0; i < sizeof bad / sizeof bad[0]; i++) { cat_init(&c); CHECK(parse_raw(&c, CAT_INFO, bad[i]) < 0 && !c.art_capable, "INFO shape %u refused", i); }
}
static const char *ROWS3 = "{\"context\":null,\"epoch\":4,\"now\":null,\"rows\":[{\"default\":true,\"image_id\":\"" IMG_A "\",\"index\":0,\"small\":true},"
    "{\"default\":false,\"image_id\":\"" IMG_A "\",\"index\":2,\"small\":true},{\"default\":true,\"image_id\":\"" IMG_B "\",\"index\":4,\"small\":false}]}";
static void manifest_cases(void) {
    cat_client c; cat_init(&c); c.art_capable = true;
    fixture liked = { "ready", NULL, TRACKS5, NULL, NULL, false, true, true, false, 5, 12, ROWS3, NULL };
    CHECK(parse(&c, CAT_STATUS, &liked) == 0 && c.state.art.present && c.state.art.epoch == 4 && c.state.art.row[0] && !c.state.art.row[1]
          && c.state.art.row[2] && c.state.art.row[4] && !strcmp(c.state.art.rows[2].image_id, IMG_A) && !c.state.art.rows[2].large
          && !c.state.art.rows[4].small && !c.state.art.has_now && !c.state.art.has_context, "rows bind indices; a duplicate handle is shared; missing rows omitted");
    fixture plain = liked; plain.art = NULL;
    CHECK(parse(&c, CAT_STATUS, &plain) == 0 && !c.state.art.present && c.state.count == 5, "STATUS without art unchanged (tracks keep three fields)");
    cat_client legacy; cat_init(&legacy);
    CHECK(parse(&legacy, CAT_STATUS, &liked) < 0, "art from a native that did not advertise it is refused");
    static const char *PLAY = "{\"phase\":\"playing\",\"generation\":9,\"pcm_samples\":10,\"pcm_nonzero\":5,\"sink_running\":true,\"failed\":false,\"control_pending\":false,\"load_pending\":false,\"join_complete\":false}";
    fixture now = liked; now.playback = PLAY;
    now.art = "{\"context\":{\"default\":true,\"image_id\":\"" IMG_B "\",\"small\":false},\"epoch\":4,\"now\":{\"default\":true,\"image_id\":\"" IMG_N "\",\"playback_generation\":9,\"small\":true},\"rows\":[]}";
    CHECK(parse(&c, CAT_STATUS, &now) == 0 && c.state.art.has_now && c.state.art.now_playback_generation == 9 && !strcmp(c.state.art.now.image_id, IMG_N)
          && c.state.art.has_context && c.state.art.context.large, "now binds the playback generation; context parsed");
    fixture albums = { "ready", NULL, "[]", NULL, ALBUMS2, false, true, false, false, 0, 13,
        "{\"context\":null,\"epoch\":2,\"now\":null,\"rows\":[{\"default\":true,\"image_id\":\"" IMG_A "\",\"index\":1,\"small\":true}]}", NULL };
    CHECK(parse(&c, CAT_STATUS, &albums) == 0 && c.state.art.row[1], "container rows index library entries");
    struct { const char *art; const char *why; } bad[] = {
        { "{\"context\":null,\"epoch\":4,\"now\":null,\"rows\":[{\"default\":true,\"image_id\":\"" IMG_A "\",\"index\":5,\"small\":true}]}", "index past the window" },
        { "{\"context\":null,\"epoch\":4,\"now\":null,\"rows\":[{\"default\":true,\"image_id\":\"" IMG_A "\",\"index\":2,\"small\":true},{\"default\":true,\"image_id\":\"" IMG_A "\",\"index\":1,\"small\":true}]}", "descending index" },
        { "{\"context\":null,\"epoch\":4,\"now\":null,\"rows\":[{\"default\":true,\"image_id\":\"" IMG_A "\",\"index\":1,\"small\":true},{\"default\":true,\"image_id\":\"" IMG_B "\",\"index\":1,\"small\":true}]}", "repeated index" },
        { "{\"context\":null,\"epoch\":4,\"now\":null,\"rows\":[{\"default\":true,\"image_id\":\"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA\",\"index\":0,\"small\":true}]}", "uppercase handle" },
        { "{\"context\":null,\"epoch\":4,\"now\":null,\"rows\":[{\"default\":true,\"image_id\":\"aaaa\",\"index\":0,\"small\":true}]}", "short handle" },
        { "{\"context\":null,\"epoch\":4,\"now\":null,\"rows\":[{\"default\":false,\"image_id\":\"" IMG_A "\",\"index\":0,\"small\":false}]}", "no size at all" },
        { "{\"context\":null,\"epoch\":4,\"now\":null,\"rows\":[{\"default\":true,\"image_id\":\"" IMG_A "\",\"index\":0,\"small\":true,\"uri\":\"x\"}]}", "extra row field" },
        { "{\"context\":null,\"epoch\":0,\"now\":null,\"rows\":[]}", "epoch zero" },
        { "{\"context\":null,\"epoch\":4,\"rows\":[]}", "missing now" },
        { "{\"context\":null,\"epoch\":4,\"now\":null,\"rows\":[],\"url\":\"https://i.scdn.co/image/x\"}", "extra manifest field" },
        { "{\"context\":null,\"epoch\":4,\"now\":{\"default\":true,\"image_id\":\"" IMG_N "\",\"playback_generation\":8,\"small\":true},\"rows\":[]}", "now for another playback generation" },
        { "{\"context\":null,\"epoch\":4,\"now\":{\"default\":true,\"image_id\":\"" IMG_N "\",\"small\":true},\"rows\":[]}", "now without its playback generation" },
        { "{\"context\":{\"default\":true,\"image_id\":\"" IMG_B "\",\"index\":0,\"small\":true},\"epoch\":4,\"now\":null,\"rows\":[]}", "context with an index" },
        { "null", "null art" } };
    for(unsigned i = 0; i < sizeof bad / sizeof bad[0]; i++) {
        fixture f = liked; f.art = bad[i].art;
        CHECK(parse(&c, CAT_STATUS, &f) < 0, "manifest refused: %s", bad[i].why);
    }
    fixture six = liked; six.art = "{\"context\":null,\"epoch\":4,\"now\":null,\"rows\":[{\"default\":true,\"image_id\":\"" IMG_A "\",\"index\":0,\"small\":true},"
        "{\"default\":true,\"image_id\":\"" IMG_A "\",\"index\":1,\"small\":true},{\"default\":true,\"image_id\":\"" IMG_A "\",\"index\":2,\"small\":true},"
        "{\"default\":true,\"image_id\":\"" IMG_A "\",\"index\":3,\"small\":true},{\"default\":true,\"image_id\":\"" IMG_A "\",\"index\":4,\"small\":true},"
        "{\"default\":true,\"image_id\":\"" IMG_A "\",\"index\":4,\"small\":true}]}";
    CHECK(parse(&c, CAT_STATUS, &six) < 0, "more than five rows refused");
    fixture signed_out = liked; signed_out.tracks = "[]"; signed_out.art = "{\"context\":null,\"epoch\":4,\"now\":null,\"rows\":[]}";
    char *at = NULL; int n = build(&signed_out); (void)n; at = strstr(json, "\"grant_present\":true"); memcpy(at, "\"grant_present\":fals", 20);
    char fixed[8192]; snprintf(fixed, sizeof fixed, "%.*se%s", (int)(at - json + 20), json, at + 20);
    c.command = CAT_STATUS; CHECK(cat_parse(&c, fixed, strlen(fixed)) < 0, "art without a grant refused");
    /* the largest STATUS still fits: five 128-byte titles, five rows of art, context and now */
    fixture full = now; full.art = "{\"context\":{\"default\":true,\"image_id\":\"" IMG_B "\",\"small\":true},\"epoch\":18446744073709551615,"
        "\"now\":{\"default\":true,\"image_id\":\"" IMG_N "\",\"playback_generation\":9,\"small\":true},\"rows\":["
        "{\"default\":true,\"image_id\":\"" IMG_A "\",\"index\":0,\"small\":true},{\"default\":true,\"image_id\":\"" IMG_A "\",\"index\":1,\"small\":true},"
        "{\"default\":true,\"image_id\":\"" IMG_A "\",\"index\":2,\"small\":true},{\"default\":true,\"image_id\":\"" IMG_A "\",\"index\":3,\"small\":true},"
        "{\"default\":true,\"image_id\":\"" IMG_A "\",\"index\":4,\"small\":true}]}";
    CHECK(parse(&c, CAT_STATUS, &full) == 0 && c.state.art.epoch == UINT64_MAX && c.state.art.row[4], "full manifest within the token budget");
}
/* a client exactly as the worker builds it */
static void art_client(cat_client *c) {
    cat_init(c); struct stat st; stat(path, &st);
    c->native_pinned = c->art_capable = true; snprintf(c->native_instance, sizeof c->native_instance, INST);
    c->native_inode = (uint64_t)st.st_ino; c->native_device = (uint64_t)st.st_dev;
}
static int begin_art(cat_client *c, cat_command command, unsigned size, uint32_t offset, uint64_t id) {
    art_client(c); return cat_begin_art(c, path, command, INST, 12, 4, IMG_A, size, offset, id, 1000);
}
static void art_request_cases(void) {
    serve();
    cat_client c;
    CHECK(begin_art(&c, CAT_ART_GET, 64, 0, 0) == 0 && !strcmp(c.request,
        "{\"v\":7,\"command\":\"art_get\",\"instance_id\":\"" INST "\",\"generation\":12,\"art_epoch\":4,\"image_id\":\"" IMG_A "\",\"size\":64,\"offset\":0,\"request_id\":0}\n")
        && c.request_len < 512, "new transfer: offset 0, request_id 0, exact native fields");
    cat_cancel(&c);
    CHECK(begin_art(&c, CAT_ART_GET, 300, 95232, 7) == 0 && strstr(c.request, "\"size\":300,\"offset\":95232,\"request_id\":7}"), "last 300 chunk with its request ID");
    cat_cancel(&c);
    CHECK(begin_art(&c, CAT_ART_CANCEL, 0, 0, 7) == 0 && !strcmp(c.request,
        "{\"v\":7,\"command\":\"art_cancel\",\"instance_id\":\"" INST "\",\"generation\":12,\"art_epoch\":4,\"request_id\":7}\n"), "cancel carries only the fences and request ID");
    cat_cancel(&c);
    CHECK(begin_art(&c, CAT_ART_GET, 640, 0, 0) < 0, "640 never requested");
    CHECK(begin_art(&c, CAT_ART_GET, 64, 100, 7) < 0, "offset off the chunk grid");
    CHECK(begin_art(&c, CAT_ART_GET, 64, 3072, 0) < 0, "a nonzero offset needs the request ID");
    CHECK(begin_art(&c, CAT_ART_GET, 64, 32768, 7) < 0, "offset beyond the 64 cap");
    CHECK(begin_art(&c, CAT_ART_CANCEL, 0, 0, 0) < 0, "cancel needs a request ID");
    art_client(&c); CHECK(cat_begin_art(&c, path, CAT_ART_GET, INST, 12, 0, IMG_A, 64, 0, 0, 1000) < 0, "epoch zero refused");
    art_client(&c); CHECK(cat_begin_art(&c, path, CAT_ART_GET, INST, 12, 4, "../../etc/passwd", 64, 0, 0, 1000) < 0, "handle must be 32 hex");
    art_client(&c); c.art_capable = false; CHECK(cat_begin_art(&c, path, CAT_ART_GET, INST, 12, 4, IMG_A, 64, 0, 0, 1000) < 0, "no request before the capability");
    art_client(&c); CHECK(cat_begin_art(&c, path, CAT_ART_GET, IMG_N, 12, 4, IMG_A, 64, 0, 0, 1000) < 0 && !c.native_pinned, "other instance refused and unpinned");
    art_client(&c); c.native_inode++; CHECK(cat_begin_art(&c, path, CAT_ART_GET, INST, 12, 4, IMG_A, 64, 0, 0, 1000) < 0 && !strcmp(c.error, "catalog_restarted"), "a replaced socket is refused");
    art_client(&c); CHECK(cat_begin_art(&c, path, CAT_LIBRARY_NEXT, INST, 12, 4, IMG_A, 64, 0, 0, 1000) < 0, "only art commands");
    /* one real exchange through the peer-checked socket, on a fresh listener (the refusals above left closed
     * connections in the old backlog) */
    close(listener); unlink(path); rmdir(dir); serve(); signal(SIGPIPE, SIG_IGN);
    cat_client x; CHECK(begin_art(&x, CAT_ART_GET, 64, 0, 0) == 0, "begin");
    CHECK(x.stage == 3 && x.sent == x.request_len, "a connected local socket gets the request at begin, before any step");
    int peer = accept(listener, NULL, NULL);
    for(int i = 0; i < 50 && x.stage < 3; i++) cat_step(&x, 1001);
    char got[512] = ""; ssize_t n = read(peer, got, sizeof got - 1); got[n > 0 ? n : 0] = 0;
    CHECK(!strcmp(got, x.request), "the exact request reaches native");
    const char *reply = "{\"accepted\":false,\"art\":{\"request_id\":3,\"state\":\"pending\"},\"error\":null,\"ok\":true,\"v\":7}\n";
    CHECK(write(peer, reply, strlen(reply)) == (ssize_t)strlen(reply), "write");
    int r = 0; for(int i = 0; i < 100 && !r; i++) r = cat_step(&x, 1002);
    CHECK(r == 1 && x.ok && x.art_reply.phase == CAT_ART_PENDING && x.art_reply.request_id == 3, "pending reply over the socket");
    bool clean = x.received == 0; for(size_t i = 0; i < sizeof x.response; i++) clean = clean && !x.response[i];
    CHECK(clean, "the reply buffer is scrubbed after the exchange");
    close(peer);
    /* a reply already waiting is read by the very first step (the request went out at begin) */
    CHECK(begin_art(&x, CAT_ART_GET, 64, 0, 0) == 0, "begin again");
    peer = accept(listener, NULL, NULL); n = read(peer, got, sizeof got - 1); got[n > 0 ? n : 0] = 0;
    CHECK(!strcmp(got, x.request) && write(peer, reply, strlen(reply)) == (ssize_t)strlen(reply), "the request is there without a step");
    usleep(20000);
    CHECK(cat_step(&x, 1003) == 1 && x.art_reply.request_id == 3, "one step reads the waiting reply");
    clean = x.received == 0; for(size_t i = 0; i < sizeof x.response; i++) clean = clean && !x.response[i];
    CHECK(clean, "scrubbed again");
    /* a reply cut short: the bytes that came are scrubbed with the cancel */
    CHECK(begin_art(&x, CAT_ART_GET, 64, 0, 0) == 0, "begin a third");
    peer = accept(listener, NULL, NULL); n = read(peer, got, sizeof got - 1);
    CHECK(write(peer, reply, 20) == 20, "a partial reply"); usleep(20000);
    CHECK(cat_step(&x, 1004) == 0 && x.received == 20, "partial reply held");
    cat_cancel(&x); clean = x.received == 0; for(size_t i = 0; i < sizeof x.response; i++) clean = clean && !x.response[i];
    CHECK(clean, "a cancel scrubs what arrived");
    close(peer);
    close(listener); unlink(path); rmdir(dir);
}
static char b64[4200];
static void encode(const unsigned char *in, size_t n) {
    static const char T[] = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    size_t o = 0;
    for(size_t i = 0; i < n; i += 3) {
        unsigned v = in[i] << 16 | (i + 1 < n ? in[i + 1] << 8 : 0) | (i + 2 < n ? in[i + 2] : 0);
        b64[o++] = T[v >> 18 & 63]; b64[o++] = T[v >> 12 & 63]; b64[o++] = i + 1 < n ? T[v >> 6 & 63] : '='; b64[o++] = i + 2 < n ? T[v & 63] : '=';
    }
    b64[o] = 0;
}
static char reply_json[8192];
static const char *ready(uint64_t id, const char *image, unsigned size, unsigned total, unsigned offset, const char *data, const char *eof) {
    snprintf(reply_json, sizeof reply_json, "{\"accepted\":false,\"art\":{\"data_b64\":\"%s\",\"eof\":%s,\"image_id\":\"%s\",\"offset\":%u,\"request_id\":%llu,\"size\":%u,\"state\":\"ready\",\"total_bytes\":%u},\"error\":null,\"ok\":true,\"v\":7}",
             data, eof, image, offset, (unsigned long long)id, size, total);
    return reply_json;
}
static cat_client rc;
static int on_reply(cat_command command, unsigned size, uint32_t offset, uint64_t id, const char *raw) {
    art_client(&rc); rc.command = command;
    snprintf(rc.art_request.image_id, sizeof rc.art_request.image_id, IMG_A); rc.art_request.size = size; rc.art_request.offset = offset; rc.art_request.request_id = id;
    return cat_parse(&rc, raw, strlen(raw));
}
static void art_reply_cases(void) {
    static unsigned char bytes[98304]; for(size_t i = 0; i < sizeof bytes; i++) bytes[i] = (unsigned char)(i * 131 + 7);
    encode(bytes, 3072); char full[4200]; snprintf(full, sizeof full, "%s", b64);
    CHECK(strlen(full) == 4096, "a full chunk is 4096 base64 characters");
    CHECK(on_reply(CAT_ART_GET, 64, 0, 0, ready(7, IMG_A, 64, 7000, 0, full, "false")) == 0 && rc.art_reply.phase == CAT_ART_READY && rc.art_reply.request_id == 7
          && rc.art_reply.length == 3072 && rc.art_reply.total == 7000 && !rc.art_reply.eof && !memcmp(rc.art_reply.data, bytes, 3072), "first chunk of a cached image");
    encode(bytes + 6144, 856);
    CHECK(on_reply(CAT_ART_GET, 64, 6144, 7, ready(7, IMG_A, 64, 7000, 6144, b64, "true")) == 0 && rc.art_reply.length == 856 && rc.art_reply.eof
          && !memcmp(rc.art_reply.data, bytes + 6144, 856), "final short chunk with exact EOF");
    encode(bytes, 1); CHECK(on_reply(CAT_ART_GET, 64, 0, 0, ready(1, IMG_A, 64, 1, 0, b64, "true")) == 0 && rc.art_reply.length == 1, "one-byte image (two pad characters)");
    encode(bytes, 2); CHECK(on_reply(CAT_ART_GET, 64, 0, 0, ready(1, IMG_A, 64, 2, 0, b64, "true")) == 0 && rc.art_reply.length == 2, "two-byte image (one pad character)");
    CHECK(on_reply(CAT_ART_GET, 300, 95232, 9, ready(9, IMG_A, 300, 98304, 95232, full, "true")) == 0 && rc.art_reply.eof, "the largest 300 image ends at 96 KiB");
    struct { const char *raw; unsigned size; uint32_t offset; uint64_t id; const char *why; } bad[] = {
        { ready(7, IMG_B, 64, 7000, 0, full, "false"), 64, 0, 0, "another handle" },
        { ready(7, IMG_A, 300, 7000, 0, full, "false"), 64, 0, 0, "another size" },
        { ready(7, IMG_A, 64, 7000, 3072, full, "false"), 64, 0, 0, "another offset" },
        { ready(8, IMG_A, 64, 7000, 3072, full, "false"), 64, 3072, 7, "another request ID" },
        { ready(0, IMG_A, 64, 7000, 0, full, "false"), 64, 0, 0, "request ID zero" },
        { ready(7, IMG_A, 64, 32769, 0, full, "false"), 64, 0, 0, "total above the 64 cap" },
        { ready(7, IMG_A, 300, 98305, 0, full, "false"), 300, 0, 0, "total above the 300 cap" },
        { ready(7, IMG_A, 64, 0, 0, "", "true"), 64, 0, 0, "empty image" },
        { ready(7, IMG_A, 64, 7000, 0, full, "true"), 64, 0, 0, "EOF too early" },
        { ready(7, IMG_A, 64, 3072, 0, full, "false"), 64, 0, 0, "missing EOF" },
        { ready(7, IMG_A, 64, 3000, 0, full, "true"), 64, 0, 0, "chunk longer than the rest" },
        { ready(7, IMG_A, 64, 7000, 0, "QUJD", "false"), 64, 0, 0, "short middle chunk" },
        { ready(7, IMG_A, 64, 1, 0, "QR==", "true"), 64, 0, 0, "nonzero pad bits" },
        { ready(7, IMG_A, 64, 1, 0, "QQ", "true"), 64, 0, 0, "missing padding" },
        { ready(7, IMG_A, 64, 3, 0, "QU =", "true"), 64, 0, 0, "whitespace" },
        { ready(7, IMG_A, 64, 3, 0, "QU\\/A", "true"), 64, 0, 0, "escaped slash" },
        { ready(7, IMG_A, 64, 3, 0, "Q=JD", "true"), 64, 0, 0, "padding in the middle" },
        { "{\"accepted\":false,\"art\":{\"request_id\":7,\"state\":\"pending\",\"x\":1},\"error\":null,\"ok\":true,\"v\":7}", 64, 0, 0, "extra pending field" },
        { "{\"accepted\":false,\"art\":{\"request_id\":8,\"state\":\"pending\"},\"error\":null,\"ok\":true,\"v\":7}", 64, 0, 7, "pending for another request" },
        { "{\"accepted\":false,\"art\":{\"request_id\":0,\"state\":\"pending\"},\"error\":null,\"ok\":true,\"v\":7}", 64, 0, 0, "pending without an ID" },
        { "{\"accepted\":true,\"art\":{\"request_id\":7,\"state\":\"pending\"},\"error\":null,\"ok\":true,\"v\":7}", 64, 0, 0, "accepted art" },
        { "{\"accepted\":false,\"art\":{\"state\":\"unavailable\"},\"error\":null,\"ok\":true,\"v\":7}", 64, 0, 0, "unavailable answers only a cancel" },
        { "{\"accepted\":false,\"art\":null,\"error\":\"http_403\",\"ok\":false,\"v\":7}", 64, 0, 0, "raw provider error" },
        { "{\"accepted\":false,\"art\":{\"state\":\"pending\",\"request_id\":7},\"error\":\"busy\",\"ok\":false,\"v\":7}", 64, 0, 0, "error with art" },
        { "{\"accepted\":false,\"art\":null,\"error\":null,\"ok\":true,\"v\":7,\"state\":{}}", 64, 0, 0, "account state in an art reply" } };
    for(unsigned i = 0; i < sizeof bad / sizeof bad[0]; i++) CHECK(on_reply(CAT_ART_GET, bad[i].size, bad[i].offset, bad[i].id, bad[i].raw) < 0, "reply refused: %s", bad[i].why);
    static const char *const errors[] = { "stale_instance", "stale_catalog", "stale_art", "busy", "art_unavailable", "art_limit", "invalid_request" };
    for(unsigned i = 0; i < 7; i++) {
        char raw[160]; snprintf(raw, sizeof raw, "{\"accepted\":false,\"art\":null,\"error\":\"%s\",\"ok\":false,\"v\":7}", errors[i]);
        CHECK(on_reply(CAT_ART_GET, 64, 0, 0, raw) == 0 && !rc.ok && !strcmp(rc.error, errors[i]) && rc.art_reply.phase == CAT_ART_NONE, "closed error %s", errors[i]);
    }
    CHECK(on_reply(CAT_ART_CANCEL, 0, 0, 7, "{\"accepted\":false,\"art\":{\"state\":\"unavailable\"},\"error\":null,\"ok\":true,\"v\":7}") == 0
          && rc.art_reply.phase == CAT_ART_UNAVAILABLE, "cancel answers unavailable");
    CHECK(on_reply(CAT_ART_CANCEL, 0, 0, 7, "{\"accepted\":false,\"art\":{\"request_id\":7,\"state\":\"pending\"},\"error\":null,\"ok\":true,\"v\":7}") < 0, "cancel never answers pending");
    /* the largest ready reply fits the existing 8191-byte reply buffer */
    CHECK(strlen(ready(UINT64_MAX, IMG_A, 300, 98304, 95232, full, "false")) < 8191, "full chunk reply fits");
}
/* ---------------- queue (spotify-queue/CONTRACT.md) ---------------- */
#define INFO_CAP(caps) "{\"v\":7,\"ok\":true,\"accepted\":false,\"error\":null,\"info\":{\"backend\":\"native\",\"capabilities\":" caps ",\"client_id\":\"65b708073fc0480ea92a077233ca87bd\",\"instance_id\":\"" INST "\",\"pairing_url\":\"https://accounts.spotify.com/pair\"}}"
#define QV(body) "{\"v\":7,\"ok\":true,\"accepted\":false,\"error\":null,\"queue\":{" body "}}"
#define QFULL(inst, kind, gen, flags, err, cur) QV("\"schema\":1,\"enabled\":true,\"instance_id\":\"" inst "\",\"epoch\":3,\"kind\":\"" kind "\",\"generation\":" gen "," flags ",\"error\":" err ",\"current\":" cur)
#define QFLAGS "\"pending\":false,\"auto_enabled\":true,\"can_next\":true,\"can_previous\":false"
#define QCUR "{\"title\":\"Song \\\"Q\\\"\",\"artist\":\"Band\",\"duration_ms\":201000}"
static void queue_cases(void) {
    cat_client c;
    cat_init(&c); CHECK(parse_raw(&c, CAT_INFO, INFO_CAP("{\"queue\":1}")) == 0 && c.queue_capable && !c.art_capable, "capabilities.queue=1 alone");
    cat_init(&c); CHECK(parse_raw(&c, CAT_INFO, INFO_CAP("{\"queue\":1,\"art\":1}")) == 0 && c.queue_capable && c.art_capable, "art and queue merged");
    cat_init(&c); CHECK(parse_raw(&c, CAT_INFO, INFO_LEGACY) == 0 && !c.queue_capable, "legacy INFO: no queue");
    const char *badinfo[] = { INFO_CAP("{\"queue\":2}"), INFO_CAP("{\"queue\":1,\"queue\":1}"), INFO_CAP("{\"queue\":1,\"x\":1}"), INFO_CAP("{\"art\":1,\"queue\":1,\"x\":1}"), INFO_CAP("{\"queue\":true}") };
    for(unsigned i = 0; i < sizeof badinfo / sizeof badinfo[0]; i++) { cat_init(&c); CHECK(parse_raw(&c, CAT_INFO, badinfo[i]) < 0 && !c.queue_capable && !c.art_capable, "queue INFO shape %u refused", i); }
    /* a pinned, queue-capable client */
    cat_init(&c); parse_raw(&c, CAT_INFO, INFO_CAP("{\"queue\":1}"));
    CHECK(parse_raw(&c, CAT_QUEUE_STATUS, QFULL(INST, "playlist", "7", QFLAGS, "null", QCUR)) == 0 && c.ok && !c.accepted && c.queue.present
          && !strcmp(c.queue.kind, "playlist") && c.queue.generation == 7 && c.queue.can_next && !c.queue.can_previous && c.queue.auto_enabled
          && c.queue.has_current && !strcmp(c.queue.title, "Song \"Q\"") && !strcmp(c.queue.artist, "Band") && c.queue.has_duration && c.queue.duration_ms == 201000,
          "queue view parsed");
    CHECK(c.state.playback.generation == 0 && c.state.count == 0, "a queue read never writes the catalog/playback state");
    CHECK(parse_raw(&c, CAT_QUEUE_STATUS, QFULL(INST, "radio", "8", QFLAGS, "\"radio_unavailable\"", "{\"title\":\"T\",\"artist\":\"\",\"duration_ms\":null}")) == 0
          && !strcmp(c.queue.error, "radio_unavailable") && c.queue.has_current && !c.queue.has_duration, "radio, fixed error, null duration");
    CHECK(parse_raw(&c, CAT_QUEUE_STATUS, QV("\"schema\":1,\"enabled\":true,\"instance_id\":\"" INST "\",\"epoch\":0,\"kind\":\"none\",\"generation\":0,\"pending\":false,\"auto_enabled\":false,\"can_next\":false,\"can_previous\":false,\"error\":null,\"current\":null")) == 0
          && c.queue.present && !strcmp(c.queue.kind, "none") && !c.queue.has_current, "empty view");
    CHECK(parse_raw(&c, CAT_QUEUE_STATUS, QFULL(INST, "playlist", "7", QFLAGS ",\"skipped\":2", "null", QCUR)) == 0
          && c.queue.skipped == 2, "skip count without settings");
    CHECK(parse_raw(&c, CAT_QUEUE_STATUS, QFULL(INST, "playlist", "7", QFLAGS ",\"skipped\":5,\"saved\":null,\"shuffle\":false,\"repeat\":\"off\"", "\"track_unavailable\"", QCUR)) == 0
          && c.queue.skipped == 5 && !strcmp(c.queue.error,"track_unavailable"), "skip giveup with settings");
    const char *badskip[] = { "-1", "4294967296", "null", "true", "1.5", "\"2\"" };
    for(unsigned i=0;i<sizeof badskip/sizeof badskip[0];i++) {
        char raw[2048]; snprintf(raw,sizeof raw,QFULL(INST,"playlist","7",QFLAGS ",\"skipped\":%s","null",QCUR),badskip[i]);
        CHECK(parse_raw(&c,CAT_QUEUE_STATUS,raw)<0,"bad skipped %s",badskip[i]);
    }
    CHECK(parse_raw(&c,CAT_QUEUE_STATUS,QFULL(INST,"playlist","7",QFLAGS ",\"skipped\":1,\"skipped\":2","null",QCUR))<0,"duplicate skipped refused");
    CHECK(parse_raw(&c,CAT_QUEUE_STATUS,QFULL(INST,"playlist","7",QFLAGS ",\"skipped\":4294967295","null",QCUR))==0&&c.queue.skipped==UINT32_MAX,"u32 skipped maximum");
    CHECK(parse_raw(&c,CAT_QUEUE_STATUS,QFULL(INST,"playlist","7",QFLAGS,"null",QCUR))==0&&c.queue.skipped==0,"legacy queue resets skipped to zero");
    cat_queue keep = c.queue;
    CHECK(parse_raw(&c, CAT_QUEUE_STATUS, "{\"v\":7,\"ok\":false,\"accepted\":false,\"error\":\"busy\",\"queue\":null}") == 0 && !c.ok && !strcmp(c.error, "busy")
          && !memcmp(&keep, &c.queue, sizeof keep), "a refused read keeps the last view");
    const char *bad[] = {
        QFULL("fedcba9876543210fedcba9876543210", "playlist", "7", QFLAGS, "null", QCUR),                                    /* another instance */
        QFULL(INST, "artist", "7", QFLAGS, "null", QCUR),                                                                     /* unknown kind */
        QFULL(INST, "playlist", "7", QFLAGS, "\"http_500\"", QCUR),                                                           /* open error */
        QFULL(INST, "playlist", "7", QFLAGS, "null", "{\"title\":\"T\",\"artist\":\"A\",\"duration_ms\":1,\"uri\":\"spotify:track:x\"}"), /* a URI */
        QFULL(INST, "playlist", "7", QFLAGS ",\"x\":1", "null", QCUR),                                                       /* extra field */
        QFULL(INST, "none", "0", QFLAGS, "null", "null"),                                                                     /* none with flags */
        "{\"v\":7,\"ok\":true,\"accepted\":true,\"error\":null,\"queue\":null}",                                              /* accepted read */
        "{\"v\":7,\"ok\":false,\"accepted\":false,\"error\":\"busy\",\"queue\":{}}",                                          /* error with a view */
        QV("\"schema\":2,\"enabled\":true,\"instance_id\":\"" INST "\",\"epoch\":0,\"kind\":\"none\",\"generation\":0,\"pending\":false,\"auto_enabled\":false,\"can_next\":false,\"can_previous\":false,\"error\":null,\"current\":null") };
    for(unsigned i = 0; i < sizeof bad / sizeof bad[0]; i++) { cat_client d = c; CHECK(parse_raw(&d, CAT_QUEUE_STATUS, bad[i]) < 0, "queue reply %u refused", i); }
    /* requests: the pinned instance and the PLAYBACK generation; refused without the capability */
    serve();
    struct stat st; stat(path, &st);
    cat_init(&c); parse_raw(&c, CAT_INFO, INFO_CAP("{\"queue\":1}")); c.native_inode = (uint64_t)st.st_ino; c.native_device = (uint64_t)st.st_dev;
    CHECK(cat_begin_queue(&c, path, CAT_QUEUE_NEXT, INST, 42, 1000) == 0 && !strncmp(c.request, "{\"v\":7,\"command\":\"next\",\"instance_id\":\"" INST "\",\"generation\":42}\n", c.request_len), "next request");
    cat_cancel(&c);
    CHECK(cat_begin_queue(&c, path, CAT_QUEUE_PREVIOUS, INST, 42, 1000) == 0 && !strncmp(c.request, "{\"v\":7,\"command\":\"previous\",\"instance_id\":\"" INST "\",\"generation\":42}\n", c.request_len), "previous request");
    cat_cancel(&c);
    CHECK(cat_begin_queue(&c, path, CAT_QUEUE_STATUS, INST, 0, 1000) == 0 && !strncmp(c.request, "{\"v\":7,\"command\":\"queue_status\"}\n", c.request_len), "queue_status request");
    cat_cancel(&c);
    CHECK(cat_begin_queue(&c, path, CAT_QUEUE_NEXT, INST, 0, 1000) < 0 && !c.native_pinned, "next without a playback generation refused");
    cat_init(&c); parse_raw(&c, CAT_INFO, INFO_CAP("{\"art\":1}")); c.native_inode = (uint64_t)st.st_ino; c.native_device = (uint64_t)st.st_dev;
    CHECK(cat_begin_queue(&c, path, CAT_QUEUE_STATUS, INST, 0, 1000) < 0 && !cat_busy(&c), "no queue capability: nothing sent");
    cat_init(&c); parse_raw(&c, CAT_INFO, INFO_CAP("{\"queue\":1}"));
    CHECK(cat_begin_queue(&c, path, CAT_QUEUE_NEXT, "fedcba9876543210fedcba9876543210", 4, 1000) < 0 && !cat_busy(&c), "another instance: nothing sent");
}
static void v8_cases(void) {
    cat_client c;cat_init(&c);
    const char *info=INFO_CAP("{\"art\":1,\"queue\":1,\"page\":20,\"position\":1,\"save\":1,\"shuffle\":1,\"repeat\":1}");
    CHECK(parse_raw(&c,CAT_INFO,info)==0&&c.page_size==CAT_PAGE_MAX&&c.position_capable&&c.save_capable&&c.shuffle_capable&&c.repeat_capable&&!c.seek_capable,"v8 capabilities");
    const char *badinfo[]={INFO_CAP("{\"page\":0}"),INFO_CAP("{\"page\":21}"),INFO_CAP("{\"position\":2}"),INFO_CAP("{\"save\":false}"),INFO_CAP("{\"repeat\":\"track\"}"),INFO_CAP("{\"page\":20,\"page\":20}")};
    for(unsigned i=0;i<sizeof badinfo/sizeof badinfo[0];i++) {cat_client d=c;CHECK(parse_raw(&d,CAT_INFO,badinfo[i])<0,"bad v8 capability %u",i);}
    static char tracks[16000];size_t used=0;tracks[used++]='[';
    for(unsigned i=0;i<CAT_PAGE_MAX;i++) {
        used+=(size_t)snprintf(tracks+used,sizeof tracks-used,"%s{\"uri\":\"spotify:track:%022u\",\"title\":\"%s\",\"artist\":\"Artist\"}",i?",":"",i+1,i==19?"Last \xf0\x9f\x99\x82":"Track");
    }
    tracks[used++]=']';tracks[used]=0;
    const char *play="{\"phase\":\"playing\",\"generation\":7,\"pcm_samples\":88200,\"pcm_nonzero\":88000,\"sink_running\":true,\"failed\":false,\"control_pending\":false,\"load_pending\":false,\"join_complete\":false,\"position_ms\":672,\"duration_ms\":201000}";
    fixture page={.phase="ready",.tracks=tracks,.paging=true,.has_more=true,.offset=20,.generation=30,.playback=play};
    CHECK(parse(&c,CAT_STATUS,&page)==0&&c.state.count==20&&c.state.playback.has_position&&c.state.playback.position_ms==672&&c.state.playback.has_duration,"twenty rows with audible position");
    CHECK(!strcmp(c.state.tracks[19].title,"Last \xf0\x9f\x99\x82"),"last UTF8 row retained");
    char manifest[4096];size_t ma=(size_t)snprintf(manifest,sizeof manifest,"{\"epoch\":1,\"rows\":[");
    for(unsigned i=0;i<CAT_PAGE_MAX;i++) ma+=(size_t)snprintf(manifest+ma,sizeof manifest-ma,"%s{\"index\":%u,\"image_id\":\"" IMG_A "\",\"small\":true,\"default\":true}",i?",":"",i);
    snprintf(manifest+ma,sizeof manifest-ma,"],\"context\":null,\"now\":null}");page.art=manifest;
    CHECK(parse(&c,CAT_STATUS,&page)==0&&c.state.art.row[19],"twenty artwork rows fit tokenizer and page");
    static char entries[14000],library[15000];size_t en=0;entries[en++]='[';
    for(unsigned i=0;i<CAT_PAGE_MAX;i++) en+=(size_t)snprintf(entries+en,sizeof entries-en,"%s{\"title\":\"Album %u\",\"artist\":\"Artist\",\"kind\":\"album\"}",i?",":"",i);
    entries[en++]=']';entries[en]=0;
    snprintf(library,sizeof library,"{\"view\":\"albums\",\"title\":\"Albums\",\"entries\":%s,\"can_previous\":false,\"can_back\":false,\"scanning\":false}",entries);
    fixture root=page;root.library=library;root.tracks="[]";root.paging=false;
    CHECK(parse(&c,CAT_STATUS,&root)==0&&c.state.library.entry_count==20&&c.state.art.row[19],"twenty library roots and art rows");
    char title[257],artist[193];memset(title,'\\',256);title[256]=0;memset(artist,'\\',192);artist[192]=0;
    used=0;tracks[used++]='[';
    for(unsigned i=0;i<CAT_PAGE_MAX;i++) used+=(size_t)snprintf(tracks+used,sizeof tracks-used,"%s{\"uri\":\"spotify:track:%022u\",\"title\":\"%s\",\"artist\":\"%s\"}",i?",":"",i+1,title,artist);
    tracks[used++]=']';tracks[used]=0;
    CHECK(parse(&c,CAT_STATUS,&page)==0&&strlen(c.state.tracks[19].title)==128&&strlen(c.state.tracks[19].artist)==96,"worst escaped full window fits response and tokenizer");
    fixture short_page=page;short_page.tracks=TRACKS5;CHECK(parse(&c,CAT_STATUS,&short_page)<0,"has_more requires full advertised page");
    fixture badplay=page;badplay.playback=PLAYBACK;CHECK(parse(&c,CAT_STATUS,&badplay)<0,"advertised position cannot disappear");
    const char *variants[]={"\"position_ms\":201001,\"duration_ms\":201000","\"position_ms\":-1,\"duration_ms\":null","\"position_ms\":0,\"duration_ms\":0","\"position_ms\":0,\"duration_ms\":86400001","\"position_ms\":0,\"duration_ms\":false","\"position_ms\":0,\"duration_ms\":null,\"position_ms\":1"};
    for(unsigned i=0;i<sizeof variants/sizeof variants[0];i++) {
        char replacement[512];snprintf(replacement,sizeof replacement,"{\"phase\":\"playing\",\"generation\":7,\"pcm_samples\":88200,\"pcm_nonzero\":88000,\"sink_running\":true,\"failed\":false,\"control_pending\":false,\"load_pending\":false,\"join_complete\":false,%s}",variants[i]);
        badplay.playback=replacement;CHECK(parse(&c,CAT_STATUS,&badplay)<0,"bad v8 playback %u",i);
    }
    CHECK(parse_raw(&c,CAT_QUEUE_STATUS,QFULL(INST,"playlist","7",QFLAGS ",\"saved\":false,\"shuffle\":true,\"repeat\":\"context\"","null",QCUR))==0
        &&c.queue.has_saved&&!c.queue.saved&&c.queue.shuffle&&c.queue.repeat==CAT_REPEAT_CONTEXT,"v8 queue settings");
    CHECK(parse_raw(&c,CAT_QUEUE_STATUS,QFULL(INST,"playlist","7",QFLAGS ",\"saved\":null,\"shuffle\":false,\"repeat\":\"track\"","null",QCUR))==0&&!c.queue.has_saved&&c.queue.repeat==CAT_REPEAT_TRACK,"unknown saved is distinct from false");
    const char *badqueue[]={QFULL(INST,"playlist","7",QFLAGS ",\"saved\":1,\"shuffle\":true,\"repeat\":\"off\"","null",QCUR),QFULL(INST,"playlist","7",QFLAGS ",\"saved\":true,\"shuffle\":true,\"repeat\":\"all\"","null",QCUR),QFULL(INST,"playlist","7",QFLAGS ",\"saved\":true","null",QCUR)};
    for(unsigned i=0;i<sizeof badqueue/sizeof badqueue[0];i++) CHECK(parse_raw(&c,CAT_QUEUE_STATUS,badqueue[i])<0,"bad v8 queue %u",i);
    close(listener);unlink(path);rmdir(dir);serve();struct stat st;stat(path,&st);
    cat_init(&c);parse_raw(&c,CAT_INFO,info);c.native_inode=(uint64_t)st.st_ino;c.native_device=(uint64_t)st.st_dev;
    CHECK(cat_begin_save(&c,path,INST,7,true,1000)==0&&strstr(c.request,"\"v\":8")&&strstr(c.request,"\"saved\":true"),"save v8 request");cat_cancel(&c);
    CHECK(cat_begin_save(&c,path,INST,7,false,1000)==0&&strstr(c.request,"\"saved\":false"),"unsave v8 request");cat_cancel(&c);
    CHECK(cat_begin_shuffle(&c,path,INST,7,true,1000)==0&&strstr(c.request,"\"on\":true"),"shuffle request");cat_cancel(&c);
    CHECK(cat_begin_repeat(&c,path,INST,7,CAT_REPEAT_TRACK,1000)==0&&strstr(c.request,"\"mode\":\"track\""),"repeat request");cat_cancel(&c);
    CHECK(cat_begin_repeat(&c,path,INST,7,(cat_repeat)9,1000)<0,"invalid repeat request");
    cat_init(&c);parse_raw(&c,CAT_INFO,INFO_LEGACY);c.native_inode=(uint64_t)st.st_ino;c.native_device=(uint64_t)st.st_dev;
    CHECK(cat_begin_save(&c,path,INST,7,true,1000)<0&&!cat_busy(&c),"save needs advertised capability");
    close(listener);unlink(path);rmdir(dir);listener=-1;
}

static void v82_cases(void) {
    cat_client c;cat_init(&c);
    const char *info="{\"v\":8,\"ok\":true,\"accepted\":false,\"error\":null,\"info\":{\"client_id\":\"65b708073fc0480ea92a077233ca87bd\",\"pairing_url\":\"https://accounts.spotify.com/pair\",\"backend\":\"native\",\"instance_id\":\"" INST "\",\"capabilities\":{\"page\":20,\"search_categories\":1,\"recent\":1,\"save\":1}}}";
    CHECK(parse_raw(&c,CAT_INFO,info)==0&&c.search_categories_capable&&c.recent_capable&&c.save_capable,"v8.2 integer capabilities");
    char badinfo[2048];snprintf(badinfo,sizeof badinfo,"%s",info);char *level=strstr(badinfo,"\"recent\":1");level[9]='2';
    CHECK(parse_raw(&c,CAT_INFO,badinfo)<0,"unknown recent version refused");
    const char *views[]={"search","artists","artist","recent","tracks","track"};
    const char *kinds[]={"tracks","artist","tracks","track",NULL,NULL};
    char library[2048];fixture f={"ready",NULL,"[]",NULL,library,false,false,false,false,0,10};
    snprintf(library,sizeof library,"{\"view\":\"search\",\"title\":\"Search\",\"entries\":[{\"title\":\"Top tracks\",\"artist\":\"\",\"kind\":\"tracks\"},{\"title\":\"Artists\",\"artist\":\"\",\"kind\":\"artists\"},{\"title\":\"Albums\",\"artist\":\"\",\"kind\":\"albums\"},{\"title\":\"Playlists\",\"artist\":\"\",\"kind\":\"playlists\"}],\"can_previous\":false,\"can_back\":false,\"scanning\":false}");
    CHECK(parse(&c,CAT_STATUS,&f)==0&&c.state.library.entry_count==4&&!strcmp(c.state.library.entries[3].kind,"playlists"),"all four search categories fit kind storage");

    for(unsigned i=0;i<6;i++) {
        snprintf(library,sizeof library,"{\"view\":\"%s\",\"title\":\"Results\",\"entries\":[%s%s%s],\"can_previous\":false,\"can_back\":true,\"scanning\":false}",views[i],kinds[i]?"{\"title\":\"Open\",\"artist\":\"Artist\",\"kind\":\"":"",kinds[i]?kinds[i]:"",kinds[i]?"\"}":"");
        f.tracks=i<4?"[]":TRACKS5;
        CHECK(parse(&c,CAT_STATUS,&f)==0&&cat_library_is_container(&c.state.library)==(i<4),"v8.2 view %s parsed",views[i]);
        f.tracks=i<4?TRACKS5:"[]";
        if(i<4) CHECK(parse(&c,CAT_STATUS,&f)<0,"v8.2 container never carries selectable tracks %s",views[i]);
    }
    f.tracks="[]";
    snprintf(library,sizeof library,"{\"view\":\"recent\",\"title\":\"Recent\",\"entries\":[{\"title\":\"Open\",\"artist\":\"\",\"kind\":\"album\"}],\"can_previous\":false,\"can_back\":false,\"scanning\":false}");
    CHECK(parse(&c,CAT_STATUS,&f)<0,"recent entry kind must be track");
    serve();struct stat st;stat(path,&st);
    cat_init(&c);parse_raw(&c,CAT_INFO,info);c.native_inode=(uint64_t)st.st_ino;c.native_device=(uint64_t)st.st_dev;
    c.state.generation=10;c.state.grant_present=true;
    CHECK(cat_begin_search_categories(&c,path,INST,10,"Doors \\\"",1000)==0&&strstr(c.request,"\"command\":\"search_categories\"")&&strstr(c.request,"\"generation\":10"),"categorized search request carries catalog identity and escaped query");cat_cancel(&c);
    CHECK(cat_begin_library(&c,path,CAT_LIBRARY_RECENT,INST,10,0,1000)==0&&strstr(c.request,"library_recent"),"recent root request");cat_cancel(&c);
    snprintf(c.state.library.view,sizeof c.state.library.view,"artist");c.state.library.present=true;c.state.library.entry_count=2;
    CHECK(cat_begin_library(&c,path,CAT_LIBRARY_OPEN,INST,10,1,1000)==0&&strstr(c.request,"\"index\":1"),"artist albums open via existing library builder");cat_cancel(&c);
    CHECK(cat_begin_search_categories(&c,path,INST,9,"x",1000)<0,"categorized search stale generation refused");
    parse_raw(&c,CAT_INFO,info);c.native_inode=(uint64_t)st.st_ino;c.native_device=(uint64_t)st.st_dev;
    CHECK(cat_begin_search_categories(&c,path,INST,10,"\n",1000)<0,"categorized search control characters refused");
    cat_init(&c);parse_raw(&c,CAT_INFO,INFO_LEGACY);c.native_inode=(uint64_t)st.st_ino;c.native_device=(uint64_t)st.st_dev;
    c.state.generation=10;c.state.grant_present=true;
    CHECK(!c.search_categories_capable&&!c.recent_capable,"legacy capabilities default false");
    CHECK(cat_begin_library(&c,path,CAT_LIBRARY_RECENT,INST,10,0,1000)<0,"recent needs capability");
    close(listener);unlink(path);rmdir(dir);listener=-1;
}


#define LYREPLY(state,sync,total,lines,provider,colors,rtl) "{\"v\":8,\"ok\":true,\"accepted\":false,\"error\":null,\"lyrics\":{\"instance_id\":\"" INST "\",\"generation\":7,\"state\":\"" state "\",\"sync\":\"" sync "\",\"offset\":0,\"total\":" total ",\"has_more\":false,\"lines\":" lines ",\"provider\":" provider ",\"colors\":" colors ",\"rtl\":" rtl "}}"
static void v83_cases(void) {
    const char *info=INFO_CAP("{\"page\":20,\"position\":1,\"lyrics\":1,\"seek\":1}");
    cat_client c;cat_init(&c);CHECK(parse_raw(&c,CAT_INFO,info)==0&&c.lyrics_capable&&c.seek_capable,"v83 capabilities");
    c.lyrics_generation=7;c.lyrics_offset=0;
    const char *available=LYREPLY("available","line","2","[{\"start_ms\":0,\"text\":\"مرحبا\"},{\"start_ms\":1000,\"text\":\"\"}]","\"Musixmatch\"","{\"background\":16777215,\"text\":0,\"highlight\":16711680}","true");
    CHECK(parse_raw(&c,CAT_LYRICS,available)==0&&c.lyrics.present&&c.lyrics.synced&&c.lyrics.rtl&&c.lyrics.has_colors&&c.lyrics.count==2&&!strcmp(c.lyrics.provider,"Musixmatch"),"synced RTL attribution and RGB");
    CHECK(!strcmp(c.lyrics.lines[0].text,"مرحبا")&&c.lyrics.lines[1].has_start&&c.lyrics.lines[1].start_ms==1000,"timed lines preserve empty separators");
    CHECK(parse_raw(&c,CAT_LYRICS,LYREPLY("available","none","1","[{\"start_ms\":null,\"text\":\"plain\"}]","\"\"","null","false"))==0&&!c.lyrics.synced&&!c.lyrics.lines[0].has_start,"unsynced has no fabricated time");
    const char *states[]={"loading","unavailable","forbidden","error"};
    for(unsigned i=0;i<4;i++) {
        char reply[700];snprintf(reply,sizeof reply,"{\"v\":8,\"ok\":true,\"accepted\":false,\"error\":null,\"lyrics\":{\"instance_id\":\"" INST "\",\"generation\":7,\"state\":\"%s\",\"sync\":\"none\",\"offset\":0,\"total\":0,\"has_more\":false,\"lines\":[],\"provider\":\"\",\"colors\":null,\"rtl\":false}}",states[i]);
        CHECK(parse_raw(&c,CAT_LYRICS,reply)==0&&c.lyrics.present&&!c.lyrics.count,"explicit lyrics state %s",states[i]);
    }
    c.lyrics_generation=8;CHECK(parse_raw(&c,CAT_LYRICS,available)<0,"stale lyrics generation rejected");c.lyrics_generation=7;
    c.lyrics_offset=40;CHECK(parse_raw(&c,CAT_LYRICS,available)<0,"wrong lyrics window rejected");c.lyrics_offset=0;
    CHECK(parse_raw(&c,CAT_LYRICS,LYREPLY("available","line","1","[{\"start_ms\":null,\"text\":\"bad\"}]","\"x\"","null","false"))<0,"malformed synced timestamp refused");
    CHECK(parse_raw(&c,CAT_LYRICS,LYREPLY("available","none","513","[]","\"x\"","null","false"))<0,"huge lyric count refused");
    CHECK(parse_raw(&c,CAT_LYRICS,LYREPLY("forbidden","none","1","[{\"start_ms\":null,\"text\":\"bad\"}]","\"x\"","null","false"))<0,"forbidden cannot carry fabricated lines");
    CHECK(parse_raw(&c,CAT_LYRICS,"{\"v\":8,\"ok\":false,\"accepted\":false,\"error\":\"stale_playback\",\"lyrics\":null}")==0&&!c.ok&&!c.lyrics.present,"refusal clears stale lyrics");
    serve();struct stat st;stat(path,&st);cat_init(&c);parse_raw(&c,CAT_INFO,info);c.native_inode=st.st_ino;c.native_device=st.st_dev;
    CHECK(cat_begin_lyrics(&c,path,INST,7,40,1000)==0&&strstr(c.request,"\"command\":\"lyrics\"")&&strstr(c.request,"\"offset\":40"),"lyrics request playback binding");cat_cancel(&c);
    CHECK(cat_begin_seek(&c,path,INST,7,12345,1000)==0&&strstr(c.request,"\"position_ms\":12345"),"seek request playback binding");cat_cancel(&c);
    CHECK(cat_begin_seek(&c,path,INST,7,UINT64_MAX,1000)<0,"seek overflow refused");
    parse_raw(&c,CAT_INFO,INFO_LEGACY);c.native_inode=st.st_ino;c.native_device=st.st_dev;
    CHECK(!c.lyrics_capable&&!c.seek_capable&&cat_begin_lyrics(&c,path,INST,7,0,1000)<0,"legacy does not request lyrics");
    close(listener);unlink(path);rmdir(dir);listener=-1;
}

static void wifi_resume_cases(void) {
    cat_client c;cat_init(&c);
    CHECK(parse_raw(&c,CAT_INFO,INFO_CAP("{\"wifi_resume\":1}"))==0&&c.wifi_resume_capable,"Wi-Fi resume capability");
    fixture f={"signed_in",NULL,"[]",NULL,NULL,true,false,false,false,0,10};
    int n=build(&f);char wire[CAT_RESPONSE_MAX+1];
    snprintf(wire,sizeof wire,"%.*s,\"reconnecting\":true}}",n-2,json);
    CHECK(parse_raw(&c,CAT_STATUS,wire)==0&&c.state.reconnecting,"optional reconnecting STATUS");
    CHECK(parse(&c,CAT_STATUS,&f)==0&&!c.state.reconnecting,"omitted flag clears reconnecting");
    parse_raw(&c,CAT_INFO,INFO_LEGACY);
    CHECK(!c.wifi_resume_capable&&parse_raw(&c,CAT_STATUS,wire)<0,"unadvertised flag rejected");
    CHECK(parse_raw(&c,CAT_INFO,INFO_CAP("{\"wifi_resume\":2}"))<0,"unknown resume version rejected");
}

/* v8.5 library_filter: the capability, the "filter" window (liked tracks / album and playlist entries) and the request */
static void v85_cases(void) {
    const char *info=INFO_CAP("{\"page\":20,\"filter\":1}");
    cat_client c;cat_init(&c);
    CHECK(parse_raw(&c,CAT_INFO,info)==0&&c.filter_capable,"v8.5 filter capability");
    CHECK(parse_raw(&c,CAT_INFO,INFO_CAP("{\"page\":20,\"filter\":2}"))<0,"unknown filter version refused");
    parse_raw(&c,CAT_INFO,info);
    char library[2048];fixture f={"ready",NULL,"[]",NULL,library,false,true,false,false,0,10};
    snprintf(library,sizeof library,"{\"view\":\"filter\",\"title\":\"love\",\"entries\":[{\"title\":\"Love Album\",\"artist\":\"Band\",\"kind\":\"album\"}],\"can_previous\":false,\"can_back\":true,\"scanning\":false,\"filter_root\":\"albums\"}");
    CHECK(parse(&c,CAT_STATUS,&f)==0&&!strcmp(c.state.library.view,"filter")&&!strcmp(c.state.library.filter_root,"albums")
          &&cat_library_is_container(&c.state.library)&&c.state.library.entry_count==1&&!strcmp(c.state.library.title,"love"),"album matches are openable entries");
    snprintf(library,sizeof library,"{\"view\":\"filter\",\"title\":\"love\",\"entries\":[{\"title\":\"Love Album\",\"artist\":\"Band\",\"kind\":\"album\"}],\"can_previous\":false,\"can_back\":true,\"scanning\":false,\"filter_root\":\"playlists\"}");
    CHECK(parse(&c,CAT_STATUS,&f)<0,"playlist matches carry playlist entries only");
    snprintf(library,sizeof library,"{\"view\":\"filter\",\"title\":\"love\",\"entries\":[],\"can_previous\":false,\"can_back\":true,\"scanning\":false,\"filter_root\":\"liked\"}");
    f.tracks=TRACKS5;
    CHECK(parse(&c,CAT_STATUS,&f)==0&&!cat_library_is_container(&c.state.library)&&c.state.count==5,"liked matches are selectable tracks");
    f.tracks="[]";f.has_more=false;
    CHECK(parse(&c,CAT_STATUS,&f)==0&&!c.state.count&&c.state.library.present,"no matches is a successful empty window");
    snprintf(library,sizeof library,"{\"view\":\"filter\",\"title\":\"love\",\"entries\":[],\"can_previous\":false,\"can_back\":true,\"scanning\":false,\"filter_root\":\"recent\"}");
    CHECK(parse(&c,CAT_STATUS,&f)<0,"unknown filter root refused");
    snprintf(library,sizeof library,"{\"view\":\"filter\",\"title\":\"love\",\"entries\":[],\"can_previous\":false,\"can_back\":true,\"scanning\":false}");
    CHECK(parse(&c,CAT_STATUS,&f)<0,"a filter window names its root");
    snprintf(library,sizeof library,"{\"view\":\"albums\",\"title\":\"Albums\",\"entries\":[],\"can_previous\":false,\"can_back\":false,\"scanning\":false,\"filter_root\":\"albums\"}");
    CHECK(parse(&c,CAT_STATUS,&f)<0,"filter_root only on a filter window");
    cat_init(&c);parse_raw(&c,CAT_INFO,INFO_LEGACY);
    snprintf(library,sizeof library,"{\"view\":\"filter\",\"title\":\"love\",\"entries\":[],\"can_previous\":false,\"can_back\":true,\"scanning\":false,\"filter_root\":\"liked\"}");
    CHECK(!c.filter_capable&&parse(&c,CAT_STATUS,&f)<0,"a filter window from a native that never advertised it is refused");
    serve();struct stat st;stat(path,&st);
    cat_init(&c);parse_raw(&c,CAT_INFO,info);c.native_inode=(uint64_t)st.st_ino;c.native_device=(uint64_t)st.st_dev;
    c.state.generation=31;c.state.grant_present=true;
    CHECK(cat_begin_library_filter(&c,path,INST,31,"liked","wa\"ter",1000)==0&&strstr(c.request,"\"v\":8,\"command\":\"library_filter\"")
          &&strstr(c.request,"\"generation\":31")&&strstr(c.request,"\"root\":\"liked\"")&&strstr(c.request,"\"query\":\"wa\\\"ter\"")&&c.command==CAT_LIBRARY_FILTER,
          "filter request carries instance, catalog generation, root and escaped query: %s",c.request);cat_cancel(&c);
    CHECK(cat_begin_library_filter(&c,path,INST,30,"albums","x",1000)<0,"filter stale generation refused");
    parse_raw(&c,CAT_INFO,info);c.native_inode=(uint64_t)st.st_ino;c.native_device=(uint64_t)st.st_dev;c.state.generation=31;c.state.grant_present=true;
    CHECK(cat_begin_library_filter(&c,path,INST,31,"recent","x",1000)<0,"filter root must be liked/albums/playlists");
    parse_raw(&c,CAT_INFO,info);c.native_inode=(uint64_t)st.st_ino;c.native_device=(uint64_t)st.st_dev;c.state.generation=31;c.state.grant_present=true;
    CHECK(cat_begin_library_filter(&c,path,INST,31,"playlists","   ",1000)<0,"blank filter query refused");
    parse_raw(&c,CAT_INFO,info);c.native_inode=(uint64_t)st.st_ino;c.native_device=(uint64_t)st.st_dev;c.state.generation=31;c.state.grant_present=true;
    CHECK(cat_begin_library_filter(&c,path,INST,31,"playlists","Mix",1000)==0&&strstr(c.request,"\"root\":\"playlists\""),"playlists filter request");cat_cancel(&c);
    cat_init(&c);parse_raw(&c,CAT_INFO,INFO_LEGACY);c.native_inode=(uint64_t)st.st_ino;c.native_device=(uint64_t)st.st_dev;c.state.generation=31;c.state.grant_present=true;
    CHECK(cat_begin_library_filter(&c,path,INST,31,"liked","x",1000)<0&&!cat_busy(&c),"filter needs the advertised capability");
    close(listener);unlink(path);rmdir(dir);listener=-1;
}
/* boot recovery: INFO recovery_retry:1, the optional state.recovery hint, and the recovery_retry request (native
 * enrollment.rs State field order: reconnecting, recovery, then art) */
#define RECOVERING(extra) "{\"v\":8,\"ok\":true,\"accepted\":false,\"error\":null,\"state\":{\"grant_present\":false,\"authorization\":" \
    "{\"id\":0,\"phase\":\"idle\",\"phone_url\":\"\",\"remaining_ms\":0,\"cancelable\":false,\"step\":\"playback\"},\"phase\":\"recovering\"," \
    "\"busy\":true,\"generation\":11,\"query\":\"\",\"offset\":0,\"tracks\":[],\"has_more\":false,\"error\":null,\"load_queued\":false," \
    "\"paging_qualified\":false,\"native_next_link_body_validated\":false,\"playback\":{\"phase\":\"idle\",\"generation\":0,\"pcm_samples\":0," \
    "\"pcm_nonzero\":0,\"sink_running\":false,\"failed\":false,\"control_pending\":false,\"load_pending\":false,\"join_complete\":false}" extra "}}"
static void recovery_retry_cases(void) {
    const char *info=INFO_CAP("{\"wifi_resume\":1,\"filter\":1,\"recovery_retry\":1}");
    cat_client c;cat_init(&c);
    CHECK(parse_raw(&c,CAT_INFO,info)==0&&c.recovery_retry_capable&&c.wifi_resume_capable&&c.filter_capable,"recovery_retry capability");
    CHECK(parse_raw(&c,CAT_STATUS,RECOVERING(",\"recovery\":{\"waiting_for_network\":true,\"retry_in_ms\":16000}"))==0
          &&c.state.recovery.present&&c.state.recovery.waiting_for_network&&c.state.recovery.retry_in_ms==16000,"recovery hint parsed");
    CHECK(parse_raw(&c,CAT_STATUS,RECOVERING(",\"recovery\":{\"waiting_for_network\":false,\"retry_in_ms\":0}"))==0
          &&c.state.recovery.present&&!c.state.recovery.waiting_for_network&&!c.state.recovery.retry_in_ms,"attempt in flight: retry_in_ms 0");
    CHECK(parse_raw(&c,CAT_STATUS,RECOVERING(""))==0&&!c.state.recovery.present,"omitted hint clears it");
    const char *bad[]={RECOVERING(",\"recovery\":{\"waiting_for_network\":false}"),
        RECOVERING(",\"recovery\":{\"waiting_for_network\":false,\"retry_in_ms\":1,\"x\":1}"),
        RECOVERING(",\"recovery\":{\"waiting_for_network\":1,\"retry_in_ms\":1}"),
        RECOVERING(",\"recovery\":{\"waiting_for_network\":false,\"retry_in_ms\":60001}"),
        RECOVERING(",\"recovery\":{\"waiting_for_network\":false,\"retry_in_ms\":-1}"),
        RECOVERING(",\"recovery\":null")};
    for(unsigned i=0;i<sizeof bad/sizeof *bad;i++) CHECK(parse_raw(&c,CAT_STATUS,bad[i])<0,"recovery hint shape %u refused",i);
    /* only while signing in from the saved grant */
    fixture ready={"ready",NULL,"[]",NULL,NULL,false,false,false,false,0,10};
    int n=build(&ready);char wire[CAT_RESPONSE_MAX+1];
    snprintf(wire,sizeof wire,"%.*s,\"recovery\":{\"waiting_for_network\":false,\"retry_in_ms\":0}}}",n-2,json);
    CHECK(parse_raw(&c,CAT_STATUS,wire)<0,"hint outside recovering refused");
    parse_raw(&c,CAT_INFO,INFO_CAP("{\"wifi_resume\":1}"));
    CHECK(!c.recovery_retry_capable&&parse_raw(&c,CAT_STATUS,RECOVERING(",\"recovery\":{\"waiting_for_network\":false,\"retry_in_ms\":1}"))<0,"unadvertised hint refused");
    CHECK(parse_raw(&c,CAT_INFO,INFO_CAP("{\"recovery_retry\":2}"))<0,"unknown recovery_retry version refused");
    /* the request: pinned instance, v8, only while recovering and only from a capable native */
    serve();struct stat st;stat(path,&st);
    cat_init(&c);parse_raw(&c,CAT_INFO,info);c.native_inode=(uint64_t)st.st_ino;c.native_device=(uint64_t)st.st_dev;
    CHECK(parse_raw(&c,CAT_STATUS,RECOVERING(",\"recovery\":{\"waiting_for_network\":false,\"retry_in_ms\":8000}"))==0,"recovering state");
    CHECK(cat_begin_recovery_retry(&c,path,INST,1000)==0&&c.command==CAT_RECOVERY_RETRY
          &&!strncmp(c.request,"{\"v\":8,\"command\":\"recovery_retry\",\"instance_id\":\"" INST "\"}\n",c.request_len),"retry request: %s",c.request);
    CHECK(cat_begin_recovery_retry(&c,path,INST,1000)<0,"one exchange at a time");cat_cancel(&c);
    /* its reply is the ordinary state envelope: accepted (a backoff was cut short) or not (an attempt already runs) */
    c.command=CAT_RECOVERY_RETRY;
    CHECK(parse_raw(&c,CAT_RECOVERY_RETRY,"{\"v\":8,\"ok\":true,\"accepted\":true,\"error\":null,\"state\":{\"grant_present\":false,\"authorization\":"
        "{\"id\":0,\"phase\":\"idle\",\"phone_url\":\"\",\"remaining_ms\":0,\"cancelable\":false,\"step\":\"playback\"},\"phase\":\"recovering\","
        "\"busy\":true,\"generation\":11,\"query\":\"\",\"offset\":0,\"tracks\":[],\"has_more\":false,\"error\":null,\"load_queued\":false,"
        "\"paging_qualified\":false,\"native_next_link_body_validated\":false,\"playback\":{\"phase\":\"idle\",\"generation\":0,\"pcm_samples\":0,"
        "\"pcm_nonzero\":0,\"sink_running\":false,\"failed\":false,\"control_pending\":false,\"load_pending\":false,\"join_complete\":false},"
        "\"recovery\":{\"waiting_for_network\":false,\"retry_in_ms\":7000}}}")==0&&c.accepted,"accepted retry reply");
    CHECK(cat_begin_recovery_retry(&c,path,"fedcba9876543210fedcba9876543210",1000)<0&&!c.native_pinned,"other instance refused");
    cat_init(&c);parse_raw(&c,CAT_INFO,info);c.native_inode=(uint64_t)st.st_ino;c.native_device=(uint64_t)st.st_dev;
    c.state.grant_present=true;snprintf(c.state.phase,sizeof c.state.phase,"ready");
    CHECK(cat_begin_recovery_retry(&c,path,INST,1000)<0&&!strcmp(c.error,"not_recovering")&&!cat_busy(&c),"signed in: nothing to retry");
    cat_init(&c);parse_raw(&c,CAT_INFO,INFO_CAP("{\"wifi_resume\":1}"));c.native_inode=(uint64_t)st.st_ino;c.native_device=(uint64_t)st.st_dev;
    parse_raw(&c,CAT_STATUS,RECOVERING(""));
    CHECK(cat_begin_recovery_retry(&c,path,INST,1000)<0&&!cat_busy(&c),"retry needs the advertised capability");
    close(listener);unlink(path);rmdir(dir);listener=-1;
}
/* v8.7 native resilience: a refused saved sign-in keeps native up, signed out without a grant, with the reason in
 * state.error and the attempt phase "error" (id 0: no pairing ran in this process). enrollment.rs StatusSnapshot order. */
#define REFUSED(phase, busy, error, id, aphase, grant) "{\"v\":8,\"ok\":true,\"accepted\":false,\"error\":null,\"state\":{\"grant_present\":" grant \
    ",\"authorization\":{\"id\":" id ",\"phase\":\"" aphase "\",\"phone_url\":\"\",\"remaining_ms\":0,\"cancelable\":false,\"step\":\"playback\"}," \
    "\"phase\":\"" phase "\",\"busy\":" busy ",\"generation\":12,\"query\":\"\",\"offset\":0,\"tracks\":[],\"has_more\":false,\"error\":" error "," \
    "\"load_queued\":false,\"paging_qualified\":false,\"native_next_link_body_validated\":false,\"playback\":{\"phase\":\"idle\",\"generation\":0," \
    "\"pcm_samples\":0,\"pcm_nonzero\":0,\"sink_running\":false,\"failed\":false,\"control_pending\":false,\"join_complete\":false,\"load_pending\":false," \
    "\"position_ms\":0,\"duration_ms\":null}}}"
#define INFO_87(caps) "{\"v\":7,\"ok\":true,\"accepted\":false,\"error\":null,\"info\":{\"client_id\":\"65b708073fc0480ea92a077233ca87bd\",\"pairing_url\":\"https://accounts.spotify.com/pair\",\"backend\":\"native\",\"instance_id\":\"" INST "\",\"capabilities\":" caps "}}"
#define CAPS_87 "{\"page\":20,\"position\":1,\"lyrics\":1,\"seek\":1,\"search_categories\":1,\"recent\":1,\"filter\":1,\"recovery_retry\":1"
/* serve one INFO request on the listener: the request text in got, the reply written back */
static void info_peer(int *peer, char *got, size_t cap, const char *reply) {
    *peer = accept(listener, NULL, NULL); ssize_t n = read(*peer, got, cap - 1); got[n > 0 ? n : 0] = 0;
    size_t length = strlen(reply); CHECK(write(*peer, reply, length) == (ssize_t)length && write(*peer, "\n", 1) == 1, "INFO reply written");
}
static int info_step(cat_client *c, uint64_t now) { int r = 0; for(int i = 0; i < 200 && !r; i++) { r = cat_step(c, now); if(!r) usleep(1000); } return r; }
static void auth_recovery_cases(void) {
    cat_client c; cat_init(&c);
    /* INFO: v8 lists auth_recovery:1; an unknown version or an unknown key beside it is still refused */
    CHECK(parse_raw(&c, CAT_INFO, INFO_87(CAPS_87 ",\"auth_recovery\":1}")) == 0 && c.auth_recovery_capable && c.recovery_retry_capable && c.page_size == 20, "v8 INFO auth_recovery:1");
    CHECK(parse_raw(&c, CAT_INFO, INFO_87(CAPS_87 "}")) == 0 && !c.auth_recovery_capable, "v7 INFO without it: not capable");
    const char *badinfo[] = { INFO_87(CAPS_87 ",\"auth_recovery\":2}"), INFO_87(CAPS_87 ",\"auth_recovery\":true}"), INFO_87(CAPS_87 ",\"auth_recovery\":1,\"auth_recovery\":1}"),
        INFO_87(CAPS_87 ",\"auth_recovery\":1,\"x\":1}"), INFO_87(CAPS_87 ",\"x\":1}") };
    for(unsigned i = 0; i < sizeof badinfo / sizeof *badinfo; i++) { cat_client d; cat_init(&d); CHECK(parse_raw(&d, CAT_INFO, badinfo[i]) < 0 && !d.auth_recovery_capable, "auth_recovery INFO shape %u refused", i); }
    /* STATUS that opted in ("auth_reason":1): each refusal reason, signed out and idle, attempt phase "error" with id 0 */
    parse_raw(&c, CAT_INFO, INFO_87(CAPS_87 ",\"auth_recovery\":1}"));
    c.status_auth_reason = true;
    CHECK(parse_raw(&c, CAT_STATUS, REFUSED("signed_out", "false", "\"credentials_refused\"", "0", "error", "false")) == 0 && !strcmp(c.state.error, "credentials_refused")
          && !strcmp(c.state.phase, "signed_out") && !c.state.grant_present && !strcmp(c.state.authorization.phase, "error"), "credentials_refused");
    CHECK(parse_raw(&c, CAT_STATUS, REFUSED("signed_out", "false", "\"premium_required\"", "0", "error", "false")) == 0 && !strcmp(c.state.error, "premium_required"), "premium_required");
    CHECK(parse_raw(&c, CAT_STATUS, REFUSED("signed_out", "false", "\"client_banned\"", "0", "error", "false")) == 0 && !strcmp(c.state.error, "client_banned"), "client_banned");
    CHECK(parse_raw(&c, CAT_STATUS, REFUSED("signed_out", "false", "\"authentication_failed\"", "0", "error", "false")) == 0 && !strcmp(c.state.error, "authentication_failed"), "authentication_failed");
    CHECK(parse_raw(&c, CAT_STATUS, REFUSED("signed_out", "false", "\"credentials_refused\"", "4", "error", "false")) == 0 && c.state.authorization.id == 4, "a refusal after a pairing in this process");
    CHECK(parse_raw(&c, CAT_STATUS, REFUSED("signed_out", "false", "\"logout_failed\"", "0", "error", "false")) == 0 && !strcmp(c.state.error, "logout_failed"), "logout_failed signed out");
    CHECK(parse_raw(&c, CAT_STATUS, REFUSED("error", "false", "\"logout_failed\"", "0", "idle", "false")) == 0 && !strcmp(c.state.phase, "error"), "logout_failed after a failed vault erase");
    CHECK(parse_raw(&c, CAT_STATUS, REFUSED("error", "false", "\"vault_failed\"", "0", "idle", "false")) == 0, "vault_failed unchanged");
    CHECK(parse_raw(&c, CAT_STATUS, REFUSED("save_unconfirmed", "false", "\"vault_unconfirmed\"", "3", "save_unconfirmed", "false")) == 0, "vault_unconfirmed unchanged");
    CHECK(parse_raw(&c, CAT_STATUS, REFUSED("signed_out", "false", "\"premium_required\"", "0", "idle", "false")) == 0, "a reason with the attempt phase idle");
    /* without the opt-in (an older native, or any reply but an opted-in STATUS) a reason in signed_out is refused; the
     * default shape native sends then is plain signed out */
    cat_client old; cat_init(&old); parse_raw(&old, CAT_INFO, INFO_87(CAPS_87 "}"));
    CHECK(parse_raw(&old, CAT_STATUS, REFUSED("signed_out", "false", "\"premium_required\"", "0", "error", "false")) < 0, "no opt-in: a reason is refused");
    CHECK(parse_raw(&old, CAT_STATUS, REFUSED("signed_out", "false", "\"premium_required\"", "0", "idle", "false")) < 0, "no opt-in: a reason is refused (idle)");
    CHECK(parse_raw(&old, CAT_STATUS, REFUSED("signed_out", "false", "\"logout_failed\"", "0", "idle", "false")) < 0, "no opt-in: logout_failed signed out refused");
    CHECK(parse_raw(&old, CAT_STATUS, REFUSED("signed_out", "false", "null", "0", "error", "false")) < 0, "no opt-in: phase error without an attempt refused");
    CHECK(parse_raw(&old, CAT_STATUS, REFUSED("signed_out", "false", "null", "0", "idle", "false")) == 0 && !old.state.error[0], "default refused shape: plain signed out");
    CHECK(parse_raw(&old, CAT_STATUS, REFUSED("error", "false", "\"logout_failed\"", "0", "idle", "false")) == 0, "default logout_failed shape: phase error");
    { cat_client d = c; d.status_auth_reason = false;
      CHECK(parse_raw(&d, CAT_STATUS, REFUSED("signed_out", "false", "\"client_banned\"", "0", "error", "false")) < 0, "capable but not opted in: refused"); }
    { cat_client d = c; d.status_auth_reason = true;
      CHECK(parse_raw(&d, CAT_LOGOUT, REFUSED("signed_out", "false", "\"client_banned\"", "0", "error", "false")) < 0, "only a STATUS reply carries the reason"); }
    const char *bad[] = {
        REFUSED("signed_out", "false", "\"account_locked\"", "0", "error", "false"),        /* not a reason */
        REFUSED("signed_out", "false", "\"vault_failed\"", "0", "idle", "false"),           /* vault errors are not signed out */
        REFUSED("signed_out", "false", "\"credentials_refused\"", "0", "error", "true"),    /* a refusal has no grant */
        REFUSED("signed_out", "true", "\"credentials_refused\"", "0", "error", "false"),    /* nor work under way */
        REFUSED("signed_out", "false", "null", "0", "error", "false"),                      /* "error" with no attempt needs a reason */
        REFUSED("ready", "false", "\"premium_required\"", "0", "error", "false"),           /* only signed out */
        REFUSED("signed_out", "false", "\"\"", "0", "error", "false") };
    for(unsigned i = 0; i < sizeof bad / sizeof *bad; i++) CHECK(parse_raw(&c, CAT_STATUS, bad[i]) < 0, "refusal shape %u refused", i);
    /* a reply that cannot opt in shows the same refused state plain: the last opted-in reason stands while it is the same
     * state (generation 12, signed out, idle); a changed state drops it */
    CHECK(parse_raw(&c, CAT_STATUS, REFUSED("signed_out", "false", "\"client_banned\"", "0", "error", "false")) == 0, "opted-in reason");
    CHECK(parse_raw(&c, CAT_LOGOUT, REFUSED("signed_out", "false", "null", "0", "idle", "false")) == 0 && !strcmp(c.state.error, "client_banned"), "the reason stands over a plain reply");
    { char next[2048]; snprintf(next, sizeof next, "%s", REFUSED("signed_out", "false", "null", "0", "idle", "false")); memcpy(strstr(next, "\"generation\":12"), "\"generation\":13", 15);
      CHECK(parse_raw(&c, CAT_LOGOUT, next) == 0 && !c.state.error[0], "a new generation drops it"); }
    CHECK(parse_raw(&c, CAT_STATUS, REFUSED("signed_out", "false", "\"client_banned\"", "0", "error", "false")) == 0
          && parse_raw(&c, CAT_STATUS, REFUSED("signed_out", "false", "null", "0", "idle", "false")) == 0 && !c.state.error[0], "an opted-in plain STATUS is the truth");
    /* the actions native admits there: Logout (erase) with the playback generation, Authorize (erase, then pair) */
    serve(); struct stat st; stat(path, &st);
    cat_init(&c); parse_raw(&c, CAT_INFO, INFO_87(CAPS_87 ",\"auth_recovery\":1}")); c.native_inode = (uint64_t)st.st_ino; c.native_device = (uint64_t)st.st_dev;
    c.status_auth_reason = true;
    CHECK(parse_raw(&c, CAT_STATUS, REFUSED("signed_out", "false", "\"client_banned\"", "0", "error", "false")) == 0, "refused state");
    CHECK(cat_begin(&c, path, CAT_LOGOUT, NULL, 0, 0, 0, 1000) == 0 && !strncmp(c.request, "{\"v\":8,\"command\":\"logout\",\"instance_id\":\"" INST "\",\"generation\":0}\n", c.request_len),
          "erase: logout request %.*s", (int)c.request_len, c.request);
    cat_cancel(&c);
    CHECK(cat_begin_authorization(&c, path, CAT_AUTHORIZE, INST, 0, 1000) == 0 && !strncmp(c.request, "{\"v\":8,\"command\":\"authorize\",\"instance_id\":\"" INST "\"}\n", c.request_len),
          "re-pair: authorize request %.*s", (int)c.request_len, c.request);
    cat_cancel(&c);
    /* STATUS opts in only to a native that advertised auth_recovery, and never anything else */
    CHECK(cat_begin(&c, path, CAT_STATUS, NULL, 0, 0, 0, 1000) == 0 && !strcmp(c.request, "{\"v\":8,\"command\":\"status\",\"auth_reason\":1}\n") && c.status_auth_reason,
          "opted-in STATUS: %s", c.request);
    cat_cancel(&c);
    CHECK(cat_begin(&c, path, CAT_SAVED_TRACKS, NULL, 0, 0, 0, 1000) == 0 && !strstr(c.request, "auth_reason") && !c.status_auth_reason, "no opt-in on other commands");
    cat_cancel(&c);
    cat_init(&c); parse_raw(&c, CAT_INFO, INFO_87(CAPS_87 "}")); c.native_inode = (uint64_t)st.st_ino; c.native_device = (uint64_t)st.st_dev;
    CHECK(cat_begin(&c, path, CAT_STATUS, NULL, 0, 0, 0, 1000) == 0 && !strcmp(c.request, "{\"v\":8,\"command\":\"status\"}\n") && !c.status_auth_reason, "v8.6 native: plain STATUS %s", c.request);
    cat_cancel(&c);
    cat_init(&c); parse_raw(&c, CAT_INFO, INFO_LEGACY); c.native_inode = (uint64_t)st.st_ino; c.native_device = (uint64_t)st.st_dev;
    CHECK(cat_begin(&c, path, CAT_STATUS, NULL, 0, 0, 0, 1000) == 0 && !strcmp(c.request, "{\"v\":7,\"command\":\"status\"}\n") && !c.status_auth_reason, "legacy native: v7 STATUS");
    cat_cancel(&c);
    close(listener); unlink(path); rmdir(dir);
    /* discovery over the socket: v7 INFO first; a v8 native (page > 5) is asked again as v8 within the same exchange */
    serve(); signal(SIGPIPE, SIG_IGN);
    char got[256]; int p1, p2;
    cat_init(&c); CHECK(cat_begin(&c, path, CAT_INFO, NULL, 0, 0, 0, 1000) == 0 && !strcmp(c.request, "{\"v\":7,\"command\":\"info\"}\n"), "INFO starts as v7");
    info_peer(&p1, got, sizeof got, INFO_87(CAPS_87 "}"));
    CHECK(!strcmp(got, "{\"v\":7,\"command\":\"info\"}\n"), "v7 INFO on the wire: %s", got);
    CHECK(info_step(&c, 1001) == 0 && cat_busy(&c) && c.command == CAT_INFO && c.native_pinned && !c.auth_recovery_capable, "a v8 native: the exchange goes on");
    info_peer(&p2, got, sizeof got, INFO_87(CAPS_87 ",\"auth_recovery\":1}"));
    CHECK(!strcmp(got, "{\"v\":8,\"command\":\"info\"}\n"), "then v8 INFO on a new connection: %s", got);
    CHECK(info_step(&c, 1002) == 1 && !cat_busy(&c) && c.native_pinned && c.auth_recovery_capable && c.page_size == 20 && c.recovery_retry_capable, "v8 INFO: auth_recovery discovered");
    close(p1); close(p2);
    /* the v8.6 native: same exchange, no flag; the current behaviour */
    cat_init(&c); cat_begin(&c, path, CAT_INFO, NULL, 0, 0, 0, 2000);
    info_peer(&p1, got, sizeof got, INFO_87(CAPS_87 "}")); CHECK(info_step(&c, 2001) == 0, "v8.6: asked again");
    info_peer(&p2, got, sizeof got, INFO_87(CAPS_87 "}")); CHECK(info_step(&c, 2002) == 1 && c.native_pinned && !c.auth_recovery_capable, "v8.6: pinned without auth_recovery");
    close(p1); close(p2);
    /* a legacy native (no page): one v7 exchange, never a v8 INFO */
    cat_init(&c); cat_begin(&c, path, CAT_INFO, NULL, 0, 0, 0, 3000);
    info_peer(&p1, got, sizeof got, INFO_LEGACY);
    CHECK(info_step(&c, 3001) == 1 && c.native_pinned && c.page_size == CAT_LEGACY_PAGE && c.request[5] == '7', "legacy native: v7 INFO only");
    close(p1);
    /* a native that refuses v8 INFO: this discovery fails, the next stays v7 and pins without the flag */
    cat_init(&c); cat_begin(&c, path, CAT_INFO, NULL, 0, 0, 0, 4000);
    info_peer(&p1, got, sizeof got, INFO_87(CAPS_87 "}")); CHECK(info_step(&c, 4001) == 0, "asked as v8");
    info_peer(&p2, got, sizeof got, "{\"v\":7,\"ok\":false,\"accepted\":false,\"error\":\"unsupported_version\",\"info\":null}");
    CHECK(info_step(&c, 4002) < 0 && !c.native_pinned && c.info_v7_only, "a refused v8 INFO: not pinned, discovery falls back to v7");
    close(p1); close(p2);
    cat_begin(&c, path, CAT_INFO, NULL, 0, 0, 0, 5000);
    info_peer(&p1, got, sizeof got, INFO_87(CAPS_87 "}"));
    CHECK(info_step(&c, 5001) == 1 && c.native_pinned && c.page_size == 20 && !c.auth_recovery_capable && c.request[5] == '7', "v7 only from then on");
    close(p1);
    /* the follow-up's socket disappears: the INFO fails like any other, unpinned */
    cat_init(&c); cat_begin(&c, path, CAT_INFO, NULL, 0, 0, 0, 6000);
    info_peer(&p1, got, sizeof got, INFO_87(CAPS_87 "}")); unlink(path);
    CHECK(info_step(&c, 6001) < 0 && !c.native_pinned && !cat_busy(&c) && !c.info_v7_only, "follow-up unreachable: INFO failed, v8 still tried next time");
    close(p1);
    close(listener); rmdir(dir); listener = -1;
}

/* v8.8 opt-in diagnostics (CONTRACT-v8.md "v8.8"): the five capabilities of a v8 INFO, "detail":1 on STATUS and on a third
 * INFO, and the fields only an opted-in reply carries. native enrollment.rs StatusSnapshot order: playback{...,failure},
 * reconnecting_reason, reconnecting, recovery{waiting_for_network,retry_in_ms,reason,attempts,retry_after_ms}. */
#define CAPS_88 CAPS_87 ",\"wifi_resume\":1,\"auth_recovery\":1,\"status_detail\":1,\"recovery_reason\":1,\"reconnecting_reason\":1,\"playback_failure\":1,\"process_uptime\":1"
/* the native fixtures recovery-rate_limited-detail.json and playback-helper-detail.json, byte for byte once minified
 * (diagnostic_status_test reads every one of them from native/service/tests/fixtures) */
static const char *FIXTURE_RATE_LIMITED = "{\"v\":8,\"ok\":true,\"accepted\":false,\"error\":null,\"state\":{\"grant_present\":false,\"authorization\":{\"id\":0,\"phase\":\"idle\",\"phone_url\":\"\",\"remaining_ms\":0,\"cancelable\":false,\"step\":\"playback\"},\"phase\":\"recovering\",\"busy\":true,\"generation\":7,\"query\":\"\",\"offset\":0,\"tracks\":[],\"has_more\":false,\"error\":null,\"load_queued\":false,\"paging_qualified\":false,\"native_next_link_body_validated\":false,\"playback\":{\"phase\":\"idle\",\"generation\":0,\"pcm_samples\":0,\"position_ms\":0,\"duration_ms\":null,\"pcm_nonzero\":0,\"sink_running\":false,\"failed\":false,\"control_pending\":false,\"load_pending\":false,\"join_complete\":false},\"recovery\":{\"waiting_for_network\":false,\"retry_in_ms\":0,\"reason\":\"rate_limited\",\"attempts\":3,\"retry_after_ms\":3000}}}";
static const char *FIXTURE_HELPER = "{\"v\":8,\"ok\":true,\"accepted\":false,\"error\":null,\"state\":{\"grant_present\":true,\"authorization\":{\"id\":0,\"phase\":\"idle\",\"phone_url\":\"\",\"remaining_ms\":0,\"cancelable\":false,\"step\":\"playback\"},\"phase\":\"ready\",\"busy\":false,\"generation\":7,\"query\":\"\",\"offset\":0,\"tracks\":[],\"has_more\":false,\"error\":null,\"load_queued\":false,\"paging_qualified\":false,\"native_next_link_body_validated\":false,\"playback\":{\"phase\":\"failed\",\"generation\":0,\"pcm_samples\":0,\"position_ms\":0,\"duration_ms\":null,\"pcm_nonzero\":0,\"sink_running\":false,\"failed\":true,\"control_pending\":false,\"load_pending\":false,\"join_complete\":false,\"failure\":\"helper\"}}}";
#define DIAG(grant, phase, busy, play_phase, generation, failed, play_extra, extra) "{\"v\":8,\"ok\":true,\"accepted\":false,\"error\":null,\"state\":{\"grant_present\":" grant \
    ",\"authorization\":{\"id\":0,\"phase\":\"idle\",\"phone_url\":\"\",\"remaining_ms\":0,\"cancelable\":false,\"step\":\"playback\"},\"phase\":\"" phase "\",\"busy\":" busy \
    ",\"generation\":7,\"query\":\"\",\"offset\":0,\"tracks\":[],\"has_more\":false,\"error\":null,\"load_queued\":false,\"paging_qualified\":false," \
    "\"native_next_link_body_validated\":false,\"playback\":{\"phase\":\"" play_phase "\",\"generation\":" generation ",\"pcm_samples\":0,\"position_ms\":0," \
    "\"duration_ms\":null,\"pcm_nonzero\":0,\"sink_running\":false,\"failed\":" failed ",\"control_pending\":false,\"load_pending\":false,\"join_complete\":false" play_extra "}" extra "}}"
#define REC(hint) DIAG("false", "recovering", "true", "idle", "0", "false", "", ",\"recovery\":{\"waiting_for_network\":false,\"retry_in_ms\":4000" hint "}")
#define RESTORE(extra) DIAG("false", "recovering", "true", "paused", "4", "false", "", extra ",\"reconnecting\":true,\"recovery\":{\"waiting_for_network\":false,\"retry_in_ms\":0}")
#define FAILED(failure) DIAG("true", "ready", "false", "failed", "5", "true", failure, "")
static void v88_cases(void) {
    cat_client c; cat_init(&c);
    /* INFO: the five flags, at level 1 only, never anything unknown beside them; uptime only in a detail INFO's reply */
    CHECK(parse_raw(&c, CAT_INFO, INFO_87(CAPS_88 "}")) == 0 && c.status_detail_capable && c.recovery_reason_capable && c.reconnecting_reason_capable
          && c.playback_failure_capable && c.process_uptime_capable && c.auth_recovery_capable && !c.has_uptime, "v8.8 INFO: every diagnostic capability");
    CHECK(parse_raw(&c, CAT_INFO, INFO_87(CAPS_87 ",\"auth_recovery\":1}")) == 0 && !c.status_detail_capable && !c.process_uptime_capable && !c.recovery_reason_capable,
          "a v8.7 native: none of them");
    const char *bad_info[] = { INFO_87(CAPS_87 ",\"status_detail\":2}"), INFO_87(CAPS_87 ",\"process_uptime\":true}"), INFO_87(CAPS_88 ",\"detail\":1}"),
        INFO_87(CAPS_88 ",\"status_detail\":1}"), INFO_87(CAPS_88 ",\"started_at_boot\":1}"), INFO_87(CAPS_88 "},\"uptime_ms\":5000") };
    for(unsigned i = 0; i < sizeof bad_info / sizeof *bad_info; i++) { cat_client d; cat_init(&d); CHECK(parse_raw(&d, CAT_INFO, bad_info[i]) < 0 && !d.native_pinned, "v8.8 INFO shape %u refused", i); }
    { cat_client d; cat_init(&d); d.info_detail = true;
      CHECK(parse_raw(&d, CAT_INFO, INFO_87(CAPS_88 "},\"uptime_ms\":5000")) == 0 && d.has_uptime && d.uptime_ms == 5000, "detail INFO: uptime_ms %llu", (unsigned long long)d.uptime_ms);
      CHECK(parse_raw(&d, CAT_INFO, INFO_87(CAPS_88 "}")) == 0 && !d.has_uptime, "detail INFO without uptime: pinned, no uptime");
      CHECK(parse_raw(&d, CAT_INFO, INFO_87(CAPS_87 ",\"status_detail\":1}" ",\"uptime_ms\":5000")) < 0, "uptime without process_uptime refused");
      const char *bad_uptime[] = { INFO_87(CAPS_88 "},\"uptime_ms\":-1"), INFO_87(CAPS_88 "},\"uptime_ms\":\"5\""), INFO_87(CAPS_88 "},\"uptime_ms\":null"),
          INFO_87(CAPS_88 "},\"uptime_ms\":1,\"uptime_ms\":1"), INFO_87(CAPS_88 "},\"uptime_ms\":1,\"started_at_boot\":true") };
      for(unsigned i = 0; i < sizeof bad_uptime / sizeof *bad_uptime; i++) CHECK(parse_raw(&d, CAT_INFO, bad_uptime[i]) < 0, "uptime shape %u refused", i); }
    /* STATUS, opted in: each reason with its attempts, retry_after_ms exactly for rate_limited */
    cat_init(&c); parse_raw(&c, CAT_INFO, INFO_87(CAPS_88 "}")); c.status_detail = true;
    CHECK(parse_raw(&c, CAT_STATUS, FIXTURE_RATE_LIMITED) == 0 && !strcmp(c.state.recovery.reason, "rate_limited") && c.state.recovery.attempts == 3
          && c.state.recovery.has_retry_after && c.state.recovery.retry_after_ms == 3000, "the native rate_limited fixture");
    CHECK(parse_raw(&c, CAT_STATUS, REC(",\"reason\":\"dns\",\"attempts\":2")) == 0 && !strcmp(c.state.recovery.reason, "dns") && c.state.recovery.attempts == 2
          && c.state.recovery.retry_in_ms == 4000 && !c.state.recovery.has_retry_after, "dns, 2 attempts");
    CHECK(parse_raw(&c, CAT_STATUS, REC("")) == 0 && c.state.recovery.present && !c.state.recovery.reason[0] && !c.state.recovery.has_attempts, "opted in, a plain hint: no reason");
    const char *bad_rec[] = { REC(",\"reason\":\"rate_limited\",\"attempts\":1"), REC(",\"reason\":\"dns\",\"attempts\":1,\"retry_after_ms\":1000"),
        REC(",\"reason\":\"dns\""), REC(",\"attempts\":1"), REC(",\"reason\":\"tls\",\"attempts\":1"), REC(",\"reason\":null,\"attempts\":1"),
        REC(",\"reason\":\"rate_limited\",\"attempts\":1,\"retry_after_ms\":60001"), REC(",\"reason\":\"dns\",\"attempts\":-1"),
        REC(",\"reason\":\"dns\",\"attempts\":1,\"x\":1"), REC(",\"reason\":\"dns\",\"reason\":\"dns\""), REC(",\"retry_after_ms\":1000") };
    for(unsigned i = 0; i < sizeof bad_rec / sizeof *bad_rec; i++) CHECK(parse_raw(&c, CAT_STATUS, bad_rec[i]) < 0, "recovery detail shape %u refused", i);
    /* reconnecting_reason: only beside reconnecting:true */
    CHECK(parse_raw(&c, CAT_STATUS, RESTORE(",\"reconnecting_reason\":\"session_lost\"")) == 0 && c.state.reconnecting && !strcmp(c.state.reconnecting_reason, "session_lost"),
          "a track restoring after a lost session");
    CHECK(parse_raw(&c, CAT_STATUS, RESTORE("")) == 0 && !c.state.reconnecting_reason[0], "restoring, no reason reported");
    CHECK(parse_raw(&c, CAT_STATUS, REC(",\"reason\":\"dns\",\"attempts\":2")) == 0, "a plain recovery");
    CHECK(parse_raw(&c, CAT_STATUS, DIAG("false", "recovering", "true", "idle", "0", "false", "", ",\"reconnecting_reason\":\"dns\",\"recovery\":{\"waiting_for_network\":false,\"retry_in_ms\":0}")) < 0,
          "reconnecting_reason without reconnecting refused");
    CHECK(parse_raw(&c, CAT_STATUS, RESTORE(",\"reconnecting_reason\":\"wifi\"")) < 0, "an unknown reconnecting reason refused");
    /* playback.failure: only with failed, one of six */
    CHECK(parse_raw(&c, CAT_STATUS, FIXTURE_HELPER) == 0 && c.state.playback.failed && !strcmp(c.state.playback.failure, "helper"), "the native helper fixture");
    CHECK(parse_raw(&c, CAT_STATUS, FAILED(",\"failure\":\"unavailable\"")) == 0 && !strcmp(c.state.playback.failure, "unavailable"), "unavailable");
    CHECK(parse_raw(&c, CAT_STATUS, FAILED("")) == 0 && !c.state.playback.failure[0], "failed, no failure reported");
    const char *bad_play[] = { FAILED(",\"failure\":\"speaker\""), FAILED(",\"failure\":null"), FAILED(",\"failure\":\"helper\",\"failure\":\"helper\""),
        DIAG("true", "ready", "false", "idle", "5", "false", ",\"failure\":\"helper\"", "") };
    for(unsigned i = 0; i < sizeof bad_play / sizeof *bad_play; i++) CHECK(parse_raw(&c, CAT_STATUS, bad_play[i]) < 0, "playback failure shape %u refused", i);
    /* without the opt-in (an older UI path, a mutation reply) every diagnostic field is refused; so from a native that did
     * not list the field's own capability */
    { cat_client d = c; d.status_detail = false;
      CHECK(parse_raw(&d, CAT_STATUS, FIXTURE_RATE_LIMITED) < 0 && parse_raw(&d, CAT_STATUS, FIXTURE_HELPER) < 0
            && parse_raw(&d, CAT_STATUS, RESTORE(",\"reconnecting_reason\":\"dns\"")) < 0, "not opted in: refused"); }
    { cat_client d = c; CHECK(parse_raw(&d, CAT_RECOVERY_RETRY, FIXTURE_RATE_LIMITED) < 0, "a mutation reply cannot carry them"); }
    { cat_client d = c; d.recovery_reason_capable = false; CHECK(parse_raw(&d, CAT_STATUS, FIXTURE_RATE_LIMITED) < 0, "recovery reason not listed: refused"); }
    { cat_client d = c; d.playback_failure_capable = false; CHECK(parse_raw(&d, CAT_STATUS, FIXTURE_HELPER) < 0, "playback failure not listed: refused"); }
    { cat_client d = c; d.reconnecting_reason_capable = false; CHECK(parse_raw(&d, CAT_STATUS, RESTORE(",\"reconnecting_reason\":\"dns\"")) < 0, "reconnecting reason not listed: refused"); }
    /* a reply that cannot opt in keeps the last opted-in cause while it shows the same recovery, restore or failure; any
     * STATUS is the truth */
    CHECK(parse_raw(&c, CAT_STATUS, REC(",\"reason\":\"server_error\",\"attempts\":4")) == 0, "server_error");
    CHECK(parse_raw(&c, CAT_RECOVERY_RETRY, REC("")) == 0 && !strcmp(c.state.recovery.reason, "server_error") && c.state.recovery.attempts == 4,
          "Try again's plain reply keeps the cause (%s)", c.state.recovery.reason);
    { cat_client d = c; d.status_detail = false; CHECK(parse_raw(&d, CAT_STATUS, REC("")) == 0 && !d.state.recovery.reason[0], "a plain STATUS drops it"); }
    CHECK(parse_raw(&c, CAT_STATUS, FAILED(",\"failure\":\"sink\"")) == 0 && parse_raw(&c, CAT_STOP, FAILED("")) == 0 && !strcmp(c.state.playback.failure, "sink"),
          "a control's reply keeps the failure");
    CHECK(parse_raw(&c, CAT_STOP, DIAG("true", "ready", "false", "failed", "6", "true", "", "")) == 0 && !c.state.playback.failure[0], "another playback drops it");
    /* the STATUS request: "detail":1 only to a native that listed status_detail, beside auth_reason or alone */
    serve(); struct stat st; stat(path, &st);
    cat_init(&c); parse_raw(&c, CAT_INFO, INFO_87(CAPS_88 "}")); c.native_inode = (uint64_t)st.st_ino; c.native_device = (uint64_t)st.st_dev;
    CHECK(cat_begin(&c, path, CAT_STATUS, NULL, 0, 0, 0, 1000) == 0 && !strcmp(c.request, "{\"v\":8,\"command\":\"status\",\"auth_reason\":1,\"detail\":1}\n")
          && c.status_detail && c.status_auth_reason, "opted-in STATUS: %s", c.request);
    cat_cancel(&c);
    CHECK(cat_begin(&c, path, CAT_SAVED_TRACKS, NULL, 0, 0, 0, 1000) == 0 && !strstr(c.request, "detail") && !c.status_detail, "never on other commands");
    cat_cancel(&c);
    c.auth_recovery_capable = false;
    CHECK(cat_begin(&c, path, CAT_STATUS, NULL, 0, 0, 0, 1000) == 0 && !strcmp(c.request, "{\"v\":8,\"command\":\"status\",\"detail\":1}\n") && c.status_detail && !c.status_auth_reason,
          "detail without auth_reason: %s", c.request);
    cat_cancel(&c);
    c.info_no_detail = true; c.auth_recovery_capable = true;
    CHECK(cat_begin(&c, path, CAT_STATUS, NULL, 0, 0, 0, 1000) == 0 && !strcmp(c.request, "{\"v\":8,\"command\":\"status\",\"auth_reason\":1}\n") && !c.status_detail,
          "a native whose detail INFO failed: no detail (%s)", c.request);
    cat_cancel(&c);
    cat_init(&c); parse_raw(&c, CAT_INFO, INFO_87(CAPS_87 ",\"auth_recovery\":1}")); c.native_inode = (uint64_t)st.st_ino; c.native_device = (uint64_t)st.st_dev;
    CHECK(cat_begin(&c, path, CAT_STATUS, NULL, 0, 0, 0, 1000) == 0 && !strcmp(c.request, "{\"v\":8,\"command\":\"status\",\"auth_reason\":1}\n") && !c.status_detail,
          "a v8.7 native: exactly as before (%s)", c.request);
    cat_cancel(&c);
    close(listener); unlink(path); rmdir(dir);
    /* discovery: v7 INFO, v8 INFO, then (status_detail and process_uptime listed) one "detail":1 INFO, in one exchange */
    serve(); signal(SIGPIPE, SIG_IGN);
    char got[256]; int p1, p2, p3;
    cat_init(&c); CHECK(cat_begin(&c, path, CAT_INFO, NULL, 0, 0, 0, 1000) == 0, "INFO");
    info_peer(&p1, got, sizeof got, INFO_87(CAPS_88 "}")); CHECK(info_step(&c, 1001) == 0 && cat_busy(&c), "v7 answered: on to v8");
    info_peer(&p2, got, sizeof got, INFO_87(CAPS_88 "}")); CHECK(!strcmp(got, "{\"v\":8,\"command\":\"info\"}\n"), "plain v8 INFO: %s", got);
    CHECK(info_step(&c, 1002) == 0 && cat_busy(&c) && c.command == CAT_INFO && c.status_detail_capable && !c.has_uptime, "v8 answered with the flags: on to detail");
    info_peer(&p3, got, sizeof got, INFO_87(CAPS_88 "},\"uptime_ms\":42000"));
    CHECK(!strcmp(got, "{\"v\":8,\"command\":\"info\",\"detail\":1}\n"), "then the detail INFO: %s", got);
    CHECK(info_step(&c, 1003) == 1 && !cat_busy(&c) && c.native_pinned && c.has_uptime && c.uptime_ms == 42000 && c.status_detail_capable && c.auth_recovery_capable,
          "detail INFO: pinned with the process uptime");
    close(p1); close(p2); close(p3);
    /* a native that lists status_detail but not process_uptime: no third INFO */
    cat_init(&c); cat_begin(&c, path, CAT_INFO, NULL, 0, 0, 0, 2000);
    info_peer(&p1, got, sizeof got, INFO_87(CAPS_87 ",\"status_detail\":1}")); CHECK(info_step(&c, 2001) == 0, "asked as v8");
    info_peer(&p2, got, sizeof got, INFO_87(CAPS_87 ",\"status_detail\":1}"));
    CHECK(info_step(&c, 2002) == 1 && c.native_pinned && c.status_detail_capable && !c.has_uptime, "no process_uptime: two INFOs only");
    close(p1); close(p2);
    /* a refused detail INFO: this discovery fails, later ones stop at the plain v8 INFO and STATUS asks for no detail */
    cat_init(&c); cat_begin(&c, path, CAT_INFO, NULL, 0, 0, 0, 3000);
    info_peer(&p1, got, sizeof got, INFO_87(CAPS_88 "}")); info_step(&c, 3001);
    info_peer(&p2, got, sizeof got, INFO_87(CAPS_88 "}")); info_step(&c, 3002);
    info_peer(&p3, got, sizeof got, "{\"v\":7,\"ok\":false,\"accepted\":false,\"error\":\"invalid_request\",\"info\":null}");
    CHECK(info_step(&c, 3003) == 1 && c.native_pinned && c.ok && !c.error[0] && c.info_no_detail && !c.info_v7_only && c.status_detail_capable && !c.has_uptime,
          "a refused detail INFO: the plain v8 pin stands, no detail from now on");
    close(p1); close(p2); close(p3);
    cat_begin(&c, path, CAT_INFO, NULL, 0, 0, 0, 4000);
    info_peer(&p1, got, sizeof got, INFO_87(CAPS_88 "}")); info_step(&c, 4001);
    info_peer(&p2, got, sizeof got, INFO_87(CAPS_88 "}"));
    CHECK(info_step(&c, 4002) == 1 && c.native_pinned && c.status_detail_capable && !c.has_uptime, "then plain v8 discovery (no third INFO), pinned");
    close(p1); close(p2);
    struct stat st2; stat(path, &st2); c.native_inode = (uint64_t)st2.st_ino; c.native_device = (uint64_t)st2.st_dev;
    CHECK(cat_begin(&c, path, CAT_STATUS, NULL, 0, 0, 0, 4100) == 0 && !strstr(c.request, "detail"), "and STATUS without detail: %s", c.request);
    cat_cancel(&c); close(accept(listener, NULL, NULL));   /* that STATUS's connection, never answered */
    /* review 1: the detail INFO is optional. Unreachable, closed without a reply, or never answered: the discovery keeps the
     * plain v8 pin each time; two such misses in a row stop asking for it */
    cat_init(&c); cat_begin(&c, path, CAT_INFO, NULL, 0, 0, 0, 5000);
    info_peer(&p1, got, sizeof got, INFO_87(CAPS_88 "}")); info_step(&c, 5001);
    info_peer(&p2, got, sizeof got, INFO_87(CAPS_88 "}")); unlink(path);
    CHECK(info_step(&c, 5002) == 1 && c.native_pinned && c.ok && !c.error[0] && c.page_size == 20 && c.status_detail_capable && c.auth_recovery_capable
          && !c.has_uptime && !c.info_no_detail && c.detail_misses == 1, "detail INFO unreachable: pinned by the v8 INFO, detail tried again next time");
    close(p1); close(p2); close(listener); rmdir(dir);
    serve();
    cat_begin(&c, path, CAT_INFO, NULL, 0, 0, 0, 6000);
    info_peer(&p1, got, sizeof got, INFO_87(CAPS_88 "}")); info_step(&c, 6001);
    info_peer(&p2, got, sizeof got, INFO_87(CAPS_88 "}")); CHECK(info_step(&c, 6002) == 0 && c.info_detail, "asked for detail again");
    p3 = accept(listener, NULL, NULL); close(p3);   /* closed without a reply */
    CHECK(info_step(&c, 6003) == 1 && c.native_pinned && !c.has_uptime && c.info_no_detail && c.detail_misses == 2, "a second miss in a row: pinned, no detail from now on");
    close(p1); close(p2);
    { struct stat s3; stat(path, &s3); c.native_inode = (uint64_t)s3.st_ino; c.native_device = (uint64_t)s3.st_dev; }
    CHECK(cat_begin(&c, path, CAT_STATUS, NULL, 0, 0, 0, 6100) == 0 && !strcmp(c.request, "{\"v\":8,\"command\":\"status\",\"auth_reason\":1}\n"), "and STATUS without detail: %s", c.request);
    cat_cancel(&c); close(accept(listener, NULL, NULL));
    /* never answered: its own 1.5 s deadline, then the pin stands */
    cat_init(&c); cat_begin(&c, path, CAT_INFO, NULL, 0, 0, 0, 7000);
    info_peer(&p1, got, sizeof got, INFO_87(CAPS_88 "}")); info_step(&c, 7001);
    info_peer(&p2, got, sizeof got, INFO_87(CAPS_88 "}")); CHECK(info_step(&c, 7002) == 0 && c.info_detail && c.deadline == 7002 + 1500, "the detail INFO's own deadline");
    p3 = accept(listener, NULL, NULL);
    CHECK(info_step(&c, 8501) == 0 && info_step(&c, 8502) == 1 && c.native_pinned && !c.has_uptime && c.detail_misses == 1 && !c.info_no_detail, "unanswered: timed out, pinned");
    { int other = info_step(&c, 9000); CHECK(other == -1 && c.native_pinned, "no exchange: cat_step reports nothing"); }
    close(p1); close(p2); close(p3);
    close(listener); unlink(path); rmdir(dir); listener = -1;
}
int main(void) {
    v88_cases();
    auth_recovery_cases();
    recovery_retry_cases();
    wifi_resume_cases();
    parser_cases();
    request_cases();
    info_cases();
    manifest_cases();
    art_request_cases();
    art_reply_cases();
    queue_cases();
    v8_cases();
    v82_cases();
    v83_cases();
    v85_cases();
    printf("catalog library+art+queue checks %d, failures %d. %s\n", checks, failures, failures ? "FAIL" : "PASS");
    return failures ? 1 : 0;
}
