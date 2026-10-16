/* Host-only: the receiver-identity decision, compiled from the shipping overlay/main.c bytes between its single
 * BEGIN/END receiver-identity markers. PHYSICALLY CIRCULAR 360x360; no device, player or queue is touched.
 * One call = one main-loop tick: (owns = spotify_owns_audio, source = spotify_home_source, the stock a2 identity, playing). */
#include <stdio.h>
#include <string.h>
#include "receiver_identity.inc"
static int checks, failures;
#define CHECK(c, ...) do { checks++; if(!(c)) { failures++; printf("FAIL: "); printf(__VA_ARGS__); printf("\n"); } } while(0)
#define LOCAL1 "/tmp/sdcard/Music/one.flac"
#define LOCAL2 "/tmp/sdcard/Music/two.flac"
#define RECV   "airplay"
int main(void) {
    receiver_id_t r; memset(&r, 0, sizeof r);
    /* no Spotify at all: a local song is shown as reported, never probed */
    CHECK(rid_step(&r, 0, 0, 1, LOCAL1, 1) == 0, "plain local playback untouched");
    /* a Spotify session: ownership begins while LOCAL1 is the stock identity; the receiver's song then appears */
    CHECK(rid_step(&r, 1, 1, 1, LOCAL1, 0) == 0, "ownership begins: nothing shown from stock");
    CHECK(rid_step(&r, 1, 1, 1, RECV, 0) == 0 && r.armed, "a path that appears during ownership is the receiver's");
    /* still latched as Home's source without ownership (session ended, no local play yet): Spotify is shown */
    CHECK(rid_step(&r, 0, 1, 1, RECV, 0) == 0, "Home still Spotify's: nothing to do");
    /* hand-off: local plays, but the stock identity is still the receiver's */
    CHECK(rid_step(&r, 0, 0, 1, RECV, 0) == RID_STALE, "receiver identity on stock Home: neutral, no probe before progress");
    CHECK(rid_step(&r, 0, 0, 1, RECV, 1) == (RID_STALE | RID_REFRESH), "first local progress: one probe");
    CHECK(rid_step(&r, 0, 0, 1, RECV, 1) == RID_STALE && rid_step(&r, 0, 0, 1, RECV, 1) == RID_STALE, "never a second probe");
    CHECK(rid_step(&r, 0, 0, 0, "", 1) == 0 && r.armed, "no track shown: nothing to hide, still remembered");
    CHECK(rid_step(&r, 0, 0, 1, RECV, 1) == RID_STALE, "the receiver identity again: neutral");
    /* the player reports the real local track: shown as reported, and the memory ends */
    CHECK(rid_step(&r, 0, 0, 1, LOCAL2, 1) == 0 && !r.armed, "a different path ends it at once");
    CHECK(rid_step(&r, 0, 0, 1, RECV, 1) == 0, "after that even the receiver path is shown as reported (no new session)");
    /* a second session that sees no new receiver a2 (its base is already the stale receiver path) */
    memset(&r, 0, sizeof r);
    rid_step(&r, 1, 1, 1, LOCAL1, 0); rid_step(&r, 1, 1, 1, RECV, 0);
    rid_step(&r, 0, 0, 1, RECV, 1);                                   /* session 1 hand-off: probe spent */
    CHECK(rid_step(&r, 1, 1, 1, RECV, 0) == 0 && rid_step(&r, 1, 1, 1, RECV, 0) == 0, "session 2 begins on the stale path");
    CHECK(rid_step(&r, 0, 0, 1, RECV, 1) == (RID_STALE | RID_REFRESH), "still neutral after session 2, and one new probe for it");
    /* ownership that never sees a new path never hides a genuine identity (e.g. the same local song replayed) */
    memset(&r, 0, sizeof r);
    rid_step(&r, 1, 1, 1, LOCAL1, 0); rid_step(&r, 1, 1, 1, LOCAL1, 0);
    CHECK(rid_step(&r, 0, 0, 1, LOCAL1, 1) == 0 && !r.armed, "no receiver a2 during ownership: the local identity is shown");
    /* ownership that began with no track: the receiver's first song arms it */
    memset(&r, 0, sizeof r);
    rid_step(&r, 1, 1, 0, "", 0);
    CHECK(rid_step(&r, 1, 1, 1, RECV, 0) == 0 && r.armed, "empty base: the receiver's song is remembered");
    CHECK(rid_step(&r, 0, 0, 1, RECV, 1) == (RID_STALE | RID_REFRESH), "and handled the same way");
    printf("receiver identity checks %d, failures %d. %s\n", checks, failures, failures ? "FAIL" : "PASS");
    return failures ? 1 : 0;
}
