"""Static check on the real overlay sources (main.c cannot be built on the host): every local playback / output /
source entry point calls the Spotify ownership gate BEFORE its first stock side effect (earliest mode-8 gating), the
stock copies (ui.c, home.c, modes.c) differ from the pinned snapshot only by Spotify lines, and the receiver guard
block is byte-identical to the archived r3 main.c. Usage: gate_order_test.py <overlay> <snapshot> <archive-main.c>"""
import difflib
import re
import sys

OVL, SNAP, R3MAIN = sys.argv[1], sys.argv[2], sys.argv[3]
checks = failures = 0


def check(cond, what):
    global checks, failures
    checks += 1
    if not cond:
        failures += 1
        print('FAIL', what)


def body(src, signature):
    i = src.find(signature)
    if i < 0:
        return None
    j = src.index('{', i)
    depth = 0
    for k in range(j, len(src)):
        depth += src[k] == '{'
        depth -= src[k] == '}'
        if depth == 0:
            return src[j:k + 1]
    return None


def first(text, tokens):
    hits = [m.start() for t in tokens for m in re.finditer(re.escape(t), text)]
    return min(hits) if hits else None


main = open(OVL + '/main.c').read()
EFFECTS = ['ipc_send_cmd', 'send_play_mode', 'mdb_reserved_slot_set', 'mdb_plan_materialize', 'modes_local_init',
           'ui_cancel_book_resume', 'ui_disarm_book_eoc', 'books_ensure_migrated', 'ui_play_list(', 'ui_play_list_ex(',
           'g_book_single_mode =', 'source_send', 'storage_mark', 'modes_output_reset']
for sig, gate in (('static int ui_play_list_ex(int list_type', 'lh_gate('),
                  ('int ui_play_playlist(long pid', 'lh_gate('),
                  ('int ui_queue_jump(int ord1', 'lh_gate('),
                  ('int ui_play_plan(mdb_plan_t *plan', 'lh_gate('),
                  ('int ui_play_book(const char *path', 'lh_gate('),
                  ('int ui_route_bt(const char *mac', 'spotify_owns_audio()'),
                  ('int ui_route_analog(void', 'spotify_owns_audio()'),
                  ('int ui_set_source_mode(int mode', 'lh_gate('),
                  ('int ui_seek_to(long ms', 'spotify_home_source()')):
    b = body(main, sig)
    g = b.find(gate) if b else -1
    e = first(b, EFFECTS) if b else None
    check(b is not None and g >= 0 and (e is None or g < e), '%s: %s before the first side effect (gate %s, effect %s)' % (sig, gate, g, e))
source = body(main, 'int ui_set_source_mode(int mode')
for refusal in ('ui_source_switch_pending()', 'g_sd_phase == SD_UNKNOWN', 'g_launch_verdict',
                'g_sd_phase == SD_HOST', 'scanner_active()', 'storage_player_guarded()', 'storage_media_local()'):
    check(source.find(refusal) >= 0 and source.find(refusal) < source.find('lh_gate('),
          'source refusal before Spotify Stop: ' + refusal)
check(main.count('#include "local_handoff.c"') == 1 and 'int ui_local_intent_run(const lh_intent *in)' in main, 'hand-off joins main.c once, with its executor')

ui = open(OVL + '/ui.c').read()
b = body(ui, 'int ui_transport_command(const char *cmd)')
check(b and b.find('spotify_transport(') < first(b, ['ipc_send_cmd', 'ui_seek_to', 'modes_output_busy', 'ui_local_playback_allowed']),
      'ui_transport_command asks Spotify first')
modes = open(OVL + '/modes.c').read()
b = body(modes, 'static int out_switch(int target, int via_mode)')
check(b and b.find('spotify_owns_audio()') < first(b, ['ipc_send_cmd', 'out_set_state']), 'out_switch refuses under Spotify first')
check('modes_spotify_source_pending(m)' in body(modes, 'static void row_cb(lv_event_t *e)')
      and 'modes_spotify_source_pending(in->pos)' in body(main, 'int ui_local_intent_run(const lh_intent *in)'),
      'direct and handed-off source changes share pending/settled selection feedback')
check('mark_pending(m)' in body(modes, 'void modes_spotify_source_pending(int m)')
      and 'lv_timer_create(settle_cb' in body(modes, 'void modes_spotify_source_pending(int m)'),
      'source hand-off feedback waits for the existing settle observation')
# the sleep timer pauses Spotify too: Spotify playing counts as playing, and its pause goes through spotify_transport (a
# fenced native Pause), checked before the stock toggle is sent
i = main.find('switch(power_sleep_decide(')
sleep = main[i:main.find('case PW_SLEEP_WAIT', i)] if i >= 0 else ''
pre = main[main.rfind('int sleep_guarded', 0, i):i] if i >= 0 else ''
check('spotify_home_playing()' in pre and 'playing || spotify_playing' in sleep, 'sleep timer: Spotify playing counts as playing')
check(sleep.find('spotify_transport(SPOTIFY_TOGGLE)') >= 0 and sleep.find('if(spotify_playing)') >= 0
      and sleep.find('if(spotify_playing)') < sleep.find('spotify_transport(SPOTIFY_TOGGLE)') < sleep.find('ipc_send_cmd("0201000C0000")'),
      'sleep timer: Spotify is paused through spotify_transport, never the stock toggle')
home = open(OVL + '/home.c').read()
check('spotify_open_now_playing()' in body(home, 'static void nav_event_cb(lv_event_t *e)'), 'Home card opens Spotify Now Playing')

for name in ('ui.c', 'home.c', 'modes.c'):
    a = open(SNAP + '/' + name).read().splitlines()
    c = open(OVL + '/' + name).read().splitlines()
    added = [l for l in difflib.unified_diff(a, c, lineterm='', n=0) if l.startswith('+') and not l.startswith('+++')]
    removed = [l for l in difflib.unified_diff(a, c, lineterm='', n=0) if l.startswith('-') and not l.startswith('---')]
    spotty = all('spotify' in l.lower() or 'Spotify' in l or l.strip() in ('+', '+}') or 'int target' in l or 'screen_show(target)' in l
                 or l.lstrip('+ ').startswith('/*') or l.lstrip('+ ').startswith('*') for l in added)
    check(spotty and len(added) <= 12 and len(removed) <= 3, '%s: only Spotify lines changed (+%d -%d)' % (name, len(added), len(removed)))


def guard(src):
    return src[src.index('/* BEGIN spotify-receiver-guard'):src.index('/* END spotify-receiver-guard')]


# a ring scrub never outlives the finger (#43): the lift ends it before any gesture is read from that touch
check(main.count('spotify_scrub_release();') == 1 and re.search(
    r'uint32_t wait = lv_timer_handler\(\);.*ts==LV_INDEV_STATE_RELEASED && prev_ts==LV_INDEV_STATE_PRESSED\)\{\s*spotify_scrub_release\(\);', main, re.S),
    'the release edge ends a ring scrub first, once LVGL has had the lift')
check(guard(main) == guard(open(R3MAIN).read()), 'receiver guard block byte-identical to r3')
print('gate order checks %d, failures %d. %s' % (checks, failures, 'FAIL' if failures else 'PASS'))
sys.exit(1 if failures else 0)
