/* Shared native v8.8 fixtures (native/service/tests/fixtures, the exact bytes native's Rust tests assert) through the
 * shipping C parser:
 *   - every default fixture parses, opted in or not, with no diagnostic field;
 *   - every detail fixture is refused without the opt-in ("detail":1 on that STATUS), or from a native that did not
 *     list the capability, and parses with it, carrying exactly the reason, attempts, retry_after_ms or failure the
 *     fixture names;
 *   - cross-check: a detail fixture is its default fixture plus the diagnostic fields, nothing else changes.
 * Host only: no socket, account, device or UI rendering. usage: diagnostic_status_test FIXTURE_DIR */
#include "catalog_ipc.c"
#include <stdlib.h>

static int failures, checks;
#define CHECK(cond, ...) do { checks++; if(!(cond)) { failures++; printf("FAIL %s:%d: ", __FILE__, __LINE__); printf(__VA_ARGS__); printf("\n"); } } while(0)

static size_t load(const char *dir, const char *name, bool detail, char *bytes, size_t cap) {
    char path[4096]; snprintf(path, sizeof path, "%s/%s-%s.json", dir, name, detail ? "detail" : "default");
    FILE *file = fopen(path, "rb"); if(!file) { printf("missing fixture %s\n", path); exit(2); }
    size_t length = fread(bytes, 1, cap, file); int extra = fgetc(file); fclose(file);
    if(extra != EOF || !length) { printf("unreadable fixture %s\n", path); exit(2); }
    return length;
}
/* a v8.8 native's client after discovery: v8 page, every capability the fixtures' state needs */
static void client(cat_client *c, bool capable, bool opted) {
    cat_init(c); c->command = CAT_STATUS; c->page_size = 20; c->native_pinned = true;
    c->recovery_retry_capable = c->wifi_resume_capable = true;
    c->status_detail_capable = c->recovery_reason_capable = c->reconnecting_reason_capable = c->playback_failure_capable = c->process_uptime_capable = capable;
    c->status_detail = opted;
}
static int parse(cat_client *c, const char *bytes, size_t length) { return cat_parse(c, bytes, length); }
/* the state with its diagnostic fields cleared: what a default reply must equal */
static cat_state plain(const cat_state *s) {
    cat_state p = *s;
    memset(p.recovery.reason, 0, sizeof p.recovery.reason); p.recovery.has_attempts = p.recovery.has_retry_after = false;
    p.recovery.attempts = p.recovery.retry_after_ms = 0;
    memset(p.reconnecting_reason, 0, sizeof p.reconnecting_reason); memset(p.playback.failure, 0, sizeof p.playback.failure);
    return p;
}

int main(int argc, char **argv) {
    if(argc != 2) return 2;
    static const char *const recovery[] = { "no_network", "clock", "dns", "unreachable", "rate_limited", "server_error", "session_lost", "unknown" };
    static const char *const playback[] = { "helper", "decoder", "sink", "network", "unavailable", "unknown" };
    char bytes[CAT_RESPONSE_MAX], plain_bytes[CAT_RESPONSE_MAX]; cat_client c, d;
    for(unsigned kind = 0; kind < 2; kind++) {
        unsigned count = kind ? 6 : 8;
        for(unsigned i = 0; i < count; i++) {
            const char *reason = kind ? playback[i] : recovery[i];
            char name[48]; snprintf(name, sizeof name, "%s-%s", kind ? "playback" : "recovery", reason);
            size_t dl = load(argv[1], name, false, plain_bytes, sizeof plain_bytes), xl = load(argv[1], name, true, bytes, sizeof bytes);
            /* default: parses whatever the client asked, no diagnostic field */
            for(int opted = 0; opted < 2; opted++) for(int capable = 0; capable < 2; capable++) {
                client(&c, capable, opted && capable);
                CHECK(parse(&c, plain_bytes, dl) == 0 && c.ok && !c.accepted && !c.state.recovery.reason[0] && !c.state.recovery.has_attempts
                      && !c.state.playback.failure[0] && !c.state.reconnecting_reason[0], "%s default (opted %d, capable %d) parses plain", name, opted, capable);
            }
            /* detail: never without the opt-in, nor from a native that did not list it */
            client(&c, true, false); CHECK(parse(&c, bytes, xl) < 0, "%s detail refused without the opt-in", name);
            client(&c, false, false); c.status_detail = true; CHECK(parse(&c, bytes, xl) < 0, "%s detail refused from a native that did not list it", name);
            client(&c, true, true); c.command = CAT_RECOVERY_RETRY; CHECK(parse(&c, bytes, xl) < 0, "%s detail refused in a reply that cannot opt in", name);
            /* with it: exactly what the fixture says */
            client(&c, true, true);
            CHECK(parse(&c, bytes, xl) == 0 && c.ok && !c.accepted, "%s detail parses opted in", name);
            if(kind) {
                CHECK(c.state.playback.failed && !strcmp(c.state.playback.failure, reason) && !c.state.recovery.present, "%s: failure %s (%s)", name, reason, c.state.playback.failure);
            } else {
                const cat_recovery *r = &c.state.recovery; bool rate = !strcmp(reason, "rate_limited");
                CHECK(r->present && !strcmp(r->reason, reason) && r->has_attempts && r->attempts == 3, "%s: reason %s, 3 attempts (%s, %u)", name, reason, r->reason, r->attempts);
                CHECK(r->has_retry_after == rate && r->retry_after_ms == (rate ? 3000u : 0u), "%s: retry_after_ms only for rate_limited (%u)", name, r->retry_after_ms);
                CHECK(r->waiting_for_network == !strcmp(reason, "no_network"), "%s: waiting_for_network agrees with the reason", name);
            }
            /* cross-check: the detail reply is the default one plus the diagnostics */
            client(&d, true, true); CHECK(parse(&d, plain_bytes, dl) == 0, "%s default parses opted in", name);
            cat_state a = plain(&c.state), b = plain(&d.state);
            CHECK(!memcmp(&a, &b, sizeof a), "%s: the detail fixture is the default one plus the diagnostic fields", name);
        }
    }
    printf("diagnostic STATUS checks %d, failures %d: 14 native default fixtures parse plain, 14 detail fixtures only opted in. %s\n",
           checks, failures, failures ? "FAIL" : "PASS");
    return failures ? 1 : 0;
}
