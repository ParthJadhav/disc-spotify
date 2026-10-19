/* SPDX-License-Identifier: GPL-3.0-or-later */
#ifndef DISC_CATALOG_IPC_H
#define DISC_CATALOG_IPC_H
#include <stdbool.h>
#include <stdint.h>
#include <stddef.h>
#define CAT_PAGE_MAX 20
#define CAT_RESPONSE_MAX 32767
#define CAT_LEGACY_PAGE 5
#define CAT_DETAIL_MISSES 2
typedef enum { CAT_REPEAT_OFF, CAT_REPEAT_CONTEXT, CAT_REPEAT_TRACK } cat_repeat;
typedef enum { CAT_STATUS, CAT_SEARCH, CAT_SELECT, CAT_LOGOUT, CAT_AUTHORIZE, CAT_CANCEL_AUTH, CAT_SERVICE_STATUS, CAT_SERVICE_LOGOUT, CAT_INFO, CAT_SAVED_TRACKS, CAT_PAIRING, CAT_PAUSE, CAT_RESUME, CAT_STOP,
    /* v7 library browser (library-browser/README.md); appended so existing values keep their numbers */
    CAT_LIBRARY_PLAYLISTS, CAT_LIBRARY_ALBUMS, CAT_LIBRARY_OPEN, CAT_LIBRARY_NEXT, CAT_LIBRARY_PREVIOUS, CAT_LIBRARY_BACK,
    /* v7 artwork (spotify-art/README.md), only after INFO advertised capabilities.art=1 */
    CAT_ART_GET, CAT_ART_CANCEL,
    /* v7 playback queue (spotify-queue/CONTRACT.md), only after INFO advertised capabilities.queue=1 */
    CAT_QUEUE_STATUS, CAT_QUEUE_NEXT, CAT_QUEUE_PREVIOUS, CAT_SAVE, CAT_SHUFFLE, CAT_REPEAT, CAT_SEARCH_CATEGORIES, CAT_LIBRARY_RECENT, CAT_LYRICS, CAT_SEEK,
    /* v8.5 search inside a library list (native/CONTRACT-v8.md), only after INFO advertised capabilities.filter=1 */
    CAT_LIBRARY_FILTER,
    /* boot recovery (native/CONTRACT-v8.md), only after INFO advertised capabilities.recovery_retry=1 */
    CAT_RECOVERY_RETRY } cat_command;
typedef struct { char instance[33], phase[17]; uint32_t generation; } cat_service_state;
typedef struct { char uri[37], title[129], artist[97]; } cat_track;
/* Optional state.library: containers carry entries, track contexts carry tracks.
 * v8.2 adds search/artists/artist/recent containers and tracks/track contexts.
 * Entry kinds also include tracks/artists/albums/playlists/artist/track. No URI or cursor. */
typedef struct { char title[129], artist[97], kind[10]; } cat_entry;
/* v8.5: view "filter" is the matches of a library_filter; filter_root ("liked"|"albums"|"playlists") names the
 * filtered collection: liked matches carry selectable tracks, album/playlist matches openable entries. */
typedef struct {
    char view[10], title[129], filter_root[10];
    cat_entry entries[CAT_PAGE_MAX];
    unsigned entry_count;
    bool present, can_previous, can_back, scanning;
} cat_library;
/* Optional state.art: opaque 128-bit handles bound to INFO instance, catalog generation and art epoch.
 * Rows index state.library.entries in a container root and state.tracks otherwise. `now` also binds the
 * playback generation. small = a 64 px image exists, large = the 300 px ("default") one. */
typedef struct { char image_id[33]; bool small, large; } cat_art_ref;
typedef struct {
    bool present, has_context, has_now, row[CAT_PAGE_MAX];
    uint64_t epoch, now_playback_generation;
    cat_art_ref rows[CAT_PAGE_MAX], context, now;
} cat_art;
#define CAT_ART_CHUNK 3072
typedef enum { CAT_ART_NONE, CAT_ART_PENDING, CAT_ART_READY, CAT_ART_UNAVAILABLE } cat_art_phase;
typedef struct {
    cat_art_phase phase;
    uint64_t request_id;
    uint32_t total, offset, length;
    bool eof;
    unsigned char data[CAT_ART_CHUNK];
} cat_art_reply;
/* The separate queue view (queue_status). Current metadata belongs to the playback generation `generation`,
 * never to the browser; it carries no URI, cursor or account data. kind "none" = no queue (all zero/false). */
typedef struct {
    bool present, enabled, pending, auto_enabled, can_next, can_previous, has_current, has_duration;
    bool has_saved, saved, shuffle;
    cat_repeat repeat;
    char instance[33], kind[9], error[24], title[129], artist[97];
    uint64_t epoch, generation, duration_ms;
    uint32_t skipped; /* unavailable items since the last admitted user action; legacy = 0 */
} cat_queue;
typedef struct {
    char phase[25], phone_url[257], step[9];
    uint64_t id;
    uint32_t remaining_ms;
    bool cancelable;
} cat_authorization;
typedef struct {
    char phase[9];
    /* v8.8 diagnostic STATUS only (playback_failure:1, "detail":1): why a failed playback failed, "" when not reported:
     * helper, decoder, sink, network, unavailable or unknown */
    char failure[12];
    uint64_t generation, pcm_samples, pcm_nonzero, position_ms, duration_ms;
    bool has_position, has_duration;
    bool sink_running, failed, control_pending, join_complete, load_pending;
} cat_playback;
/* Optional state.recovery while native signs in from the saved grant (recovery_retry:1): the network has no default
 * route yet, and the remaining backoff (0 while an attempt runs). A v8.8 diagnostic STATUS (recovery_reason:1,
 * "detail":1) adds the cause, the failed attempts since recovery began and, only for rate_limited, Spotify's requested
 * wait (the capped Retry-After floor native already applies to its backoff, not a timer of its own). */
typedef struct {
    bool present, waiting_for_network, has_attempts, has_retry_after;
    uint32_t retry_in_ms, attempts, retry_after_ms;
    char reason[16];   /* "" (not reported), no_network, clock, dns, unreachable, rate_limited, server_error, session_lost, unknown */
} cat_recovery;
typedef struct {
    char phase[25], query[97], error[48];
    uint64_t generation;
    uint32_t offset;
    cat_track tracks[CAT_PAGE_MAX];
    unsigned count;
    /* The next-link witness is request-scoped; use only an accepted STATUS reply. */
    bool busy, has_more, load_queued, grant_present, paging_qualified, native_next_link_body_validated, reconnecting;
    cat_authorization authorization;
    cat_playback playback;
    cat_library library;
    cat_art art;
    cat_recovery recovery;
    /* v8.8 diagnostic STATUS only (reconnecting_reason:1): why a track being restored waits, the recovery reason enum */
    char reconnecting_reason[16];
} cat_state;
typedef struct {
    char instance[33], verification_uri[257], user_code[33];
    uint64_t authorization_id;
    uint32_t remaining_ms;
    bool valid;
} cat_pairing;
/* v8.3: current playback only, <=40 lines x 200 UTF-8 bytes per window.
 * Unsynced lines have has_start=false. Display provider alongside the lyrics. */
#define CAT_LYRICS_LINES 40
#define CAT_LYRICS_TEXT 200
typedef enum { CAT_LYRICS_LOADING, CAT_LYRICS_AVAILABLE, CAT_LYRICS_UNAVAILABLE, CAT_LYRICS_FORBIDDEN, CAT_LYRICS_ERROR } cat_lyrics_phase;
typedef struct {
    bool present, synced, rtl, has_more, has_colors;
    cat_lyrics_phase phase;
    char instance[33], provider[201];
    uint64_t generation;
    uint32_t offset, total, count, background, text, highlight;
    struct { bool has_start; uint64_t start_ms; char text[CAT_LYRICS_TEXT+1]; } lines[CAT_LYRICS_LINES];
} cat_lyrics;
typedef struct {
    int fd, stage;
    cat_command command;
    uint64_t deadline;
    char request[512], response[CAT_RESPONSE_MAX+1], error[48];
    size_t sent, request_len, received;
    bool ok, accepted;
    cat_state state;
    cat_pairing pairing;
    cat_service_state service;
    char native_client_id[33], native_instance[33], expected_instance[33];
    uint64_t expected_authorization, request_started;
    bool native_pinned, art_capable, queue_capable;
    bool position_capable, save_capable, shuffle_capable, repeat_capable, seek_capable;
    bool search_categories_capable, recent_capable, lyrics_capable, wifi_resume_capable, filter_capable, recovery_retry_capable;
    /* v8.7: a refused or unsaved sign-in can be erased (logout) or replaced (authorize) without a restart. Only v8 INFO
     * lists it, so a v7 INFO that pins a v8 native (page > 5) is followed, inside the same cat_step exchange, by one v8
     * INFO on a new connection. A v8 INFO answered with anything unparsable sets info_v7_only: discovery stays v7. */
    bool auth_recovery_capable, info_v7_only;
    /* the STATUS in flight opted in with "auth_reason":1 (sent only with auth_recovery, v8, STATUS only): only its reply
     * may carry a refusal reason in a signed-out state */
    bool status_auth_reason;
    /* v8.8 diagnostics, listed only by a v8 INFO. status_detail lets a v8 STATUS or INFO opt in with "detail":1
     * (independently of auth_reason); the other four name what the opted-in replies may carry. */
    bool status_detail_capable, recovery_reason_capable, reconnecting_reason_capable, playback_failure_capable, process_uptime_capable;
    /* the STATUS in flight opted in with "detail":1 (only its reply may carry recovery.reason, attempts, retry_after_ms,
     * reconnecting_reason, playback.failure); the INFO in flight is the "detail":1 one (only its reply carries uptime_ms) */
    bool status_detail, info_detail;
    /* a "detail":1 INFO was answered with anything unparsable: this native's diagnostics are not used (discovery stays
     * plain v8, STATUS never opts in to detail). Like info_v7_only, it outlives a failure. */
    bool info_no_detail;
    /* the detail INFO's transport failures in a row (no answer, a broken connection): the discovery keeps the plain v8
     * pin each time, and CAT_DETAIL_MISSES of them set info_no_detail */
    unsigned detail_misses;
    /* the native process's monotonic uptime from the last detail INFO (process_uptime:1); has_uptime only right after a
     * successful discovery that asked for it */
    bool has_uptime;
    uint64_t uptime_ms;
    char path[128];   /* the socket of the INFO in flight, for that follow-up */
    cat_lyrics lyrics;
    uint64_t lyrics_generation; uint32_t lyrics_offset;
    unsigned page_size; /* INFO page, or 5 for a legacy native */
    uint64_t native_inode, native_device, observed_inode, observed_device;
    /* the one art request in flight on this client and its decoded reply */
    struct { char image_id[33]; uint32_t size, offset; uint64_t request_id; } art_request;
    cat_art_reply art_reply;
    cat_queue queue;   /* the last accepted queue_status view (present=false until one is parsed) */
} cat_client;
void cat_init(cat_client *client);
void cat_cancel(cat_client *client);
bool cat_busy(const cat_client *client);
/* All filesystem/socket checks and I/O are nonblocking; no network or files created. */
int cat_begin(cat_client *client,const char *path,cat_command command,const char *query,
              uint32_t offset,uint64_t generation,unsigned index,uint64_t now);
int cat_step(cat_client *client,uint64_t now);
int cat_parse(cat_client *client,const char *json,size_t length);
int cat_begin_authorization(cat_client *client,const char *path,cat_command command,
                            const char *instance,uint64_t authorization_id,uint64_t now);
void cat_clear_pairing(cat_client *client);
int cat_begin_playback(cat_client *client,const char *path,cat_command command,
                       const char *instance,uint64_t generation,uint64_t now);
/* v8.2: category search and recent are fenced library roots. Use the container helper
 * for search/artists/artist/recent as well as playlists/albums; tracks/track are selectable. */
bool cat_library_is_container(const cat_library *);
int cat_begin_search_categories(cat_client *,const char *path,const char *instance,uint64_t generation,const char *query,uint64_t now);
/* v8.5: filter the user's own Liked Songs, saved albums or playlists ("liked"|"albums"|"playlists") by a Search-rule
 * query; fenced by the pinned instance and the current catalog generation. The reply is a library window (view "filter"). */
int cat_begin_library_filter(cat_client *,const char *path,const char *instance,uint64_t generation,const char *root,const char *query,uint64_t now);
/* Library navigation: the pinned instance and the current catalog generation; index only for OPEN. */
int cat_begin_library(cat_client *client,const char *path,cat_command command,
                      const char *instance,uint64_t generation,unsigned index,uint64_t now);
/* Artwork: GET (size 64|300, offset a multiple of 3072, request_id 0 only for a new transfer at offset 0)
 * or CANCEL (request_id only). Refused unless pinned to this instance and INFO advertised art. */
int cat_begin_art(cat_client *client,const char *path,cat_command command,const char *instance,uint64_t generation,
                  uint64_t art_epoch,const char *image_id,unsigned size,uint32_t offset,uint64_t request_id,uint64_t now);
/* Queue: STATUS reads the view; NEXT/PREVIOUS carry the pinned instance and the current PLAYBACK generation.
 * Refused unless pinned to this instance and INFO advertised capabilities.queue=1. */
int cat_begin_queue(cat_client *client,const char *path,cat_command command,const char *instance,uint64_t generation,uint64_t now);
/* v8 controls use PLAYBACK generation, independently of catalog navigation. */
int cat_begin_save(cat_client *,const char *path,const char *instance,uint64_t generation,bool saved,uint64_t now);
int cat_begin_shuffle(cat_client *,const char *path,const char *instance,uint64_t generation,bool on,uint64_t now);
int cat_begin_repeat(cat_client *,const char *path,const char *instance,uint64_t generation,cat_repeat mode,uint64_t now);
int cat_begin_lyrics(cat_client *,const char *path,const char *instance,uint64_t generation,uint32_t offset,uint64_t now);
int cat_begin_seek(cat_client *,const char *path,const char *instance,uint64_t generation,uint64_t position_ms,uint64_t now);
/* Attempt the saved sign-in now instead of waiting out the backoff: the pinned instance only. */
int cat_begin_recovery_retry(cat_client *,const char *path,const char *instance,uint64_t now);
int cat_begin_service(cat_client *client,const char *path,bool logout,const cat_service_state *expected,uint64_t now);
#endif
