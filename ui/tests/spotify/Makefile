# Host-only tests of the Spotify UI. Run from the repo: make -C ui/tests/spotify all OUT=build/ui-tests
# Host-only geometry/behaviour test of the circular Spotify overlay. No device, network or Docker.
#   make -C tests OUT=<private empty dir>      builds and runs; frames land in $(OUT)/frames
#   make -C tests guard OUT=<private empty dir> runs only the local-init receiver guard test
#   make -C tests parser OUT=<private empty dir> runs the catalog_ipc library parser/request test
HERE := $(patsubst %/,%,$(dir $(abspath $(lastword $(MAKEFILE_LIST)))))
UI   := $(abspath $(HERE)/../..)
OVL  := $(UI)
UP   := $(HERE)/fixtures/upstream
PARTS := $(wildcard $(UI)/spotify/*.c) $(UI)/spotify/product_mark.h $(UI)/spotify_keyboard.c $(UI)/spotify_keyboard.h $(UI)/spotify_gate.h
OUT  ?= $(error set OUT to a private build directory)
CC   := cc
CFLAGS := -O1 -std=gnu11 -DDISKOS_HOST -DLV_CONF_INCLUDE_SIMPLE '-DLV_SHIPPING_CONF="$(UI)/lv_conf.h"' \
  -I$(HERE) -I$(OVL) -I$(UI) -Wall -Wno-unused-function -ffp-contract=off
# Tests that #include the shipping catalog_ipc.c build it as ui/Makefile does: -D_GNU_SOURCE (glibc hides struct ucred,
# which its SO_PEERCRED check needs, without it; macOS uses getpeereid and ignores the macro).
CAT_IPC := -D_GNU_SOURCE
LVGL_SRCS := $(sort $(shell find $(UI)/lvgl/src -name '*.c'))
LVGL_OBJS := $(patsubst $(UI)/%.c,$(OUT)/obj/%.o,$(LVGL_SRCS))
GATE_OBJ := $(OUT)/spotify_gate.o
SAN_GATE_OBJ := $(OUT)/san/spotify_gate.o

run: $(OUT)/geometry_test
	cd $(OUT) && ./geometry_test

$(OUT)/geometry_test: $(HERE)/geometry_test.c $(PARTS) $(OVL)/local_handoff.c $(OVL)/local_handoff.h $(OVL)/spotify_catalog.c $(OVL)/spotify_catalog.h $(OVL)/product.h $(OVL)/spotify_keyboard.c $(OVL)/spotify_keyboard.h $(OVL)/catalog_ipc.h $(OVL)/screens.h $(HERE)/lv_conf.h $(LVGL_OBJS) $(GATE_OBJ)
	@$(CC) $(CFLAGS) -o $@ $(HERE)/geometry_test.c $(UI)/font_icons_20.c $(UI)/font_icons_28.c $(LVGL_OBJS) $(GATE_OBJ) -lm

# The command gate and pending state, compiled on its own as ui/Makefile does: no LVGL on its include path, warnings are
# errors. The screen tests link this object.
GATE_CC := $(CC) -O1 -std=gnu11 -Wall -Wextra -Werror
$(GATE_OBJ): $(UI)/spotify_gate.c $(UI)/spotify_gate.h $(UI)/catalog_ipc.h
	@mkdir -p $(OUT)
	@$(GATE_CC) -c -o $@ $<
gate: $(OUT)/gate_test
	$(OUT)/gate_test

$(OUT)/gate_test: $(HERE)/gate_test.c $(UI)/catalog_ipc.c $(UI)/spotify_gate.h $(UI)/catalog_ipc.h $(GATE_OBJ)
	@$(GATE_CC) $(CAT_IPC) -I$(UI) -o $@ $< $(UI)/catalog_ipc.c $(GATE_OBJ)

$(OUT)/obj/%.o: $(UI)/%.c $(HERE)/lv_conf.h
	@mkdir -p $(dir $@)
	@$(CC) $(CFLAGS) -w -c $< -o $@
# These fixtures create fixed filenames exclusively. Reuse the build, never an old fixture tree.
fresh_fixture = set -e; work=$$(mktemp -d "$(abspath $(OUT))/$@.XXXXXX"); trap 'rm -rf "$$work"' EXIT; $(1) "$$work"

# The guard block is compiled from the shipping overlay/main.c bytes, between its single BEGIN/END markers.
guard: $(OUT)/receiver_guard_test
	@$(call fresh_fixture,$(OUT)/receiver_guard_test)

$(OUT)/receiver_guard.inc: $(OVL)/main.c
	@test "$$(grep -c '^/\* BEGIN spotify-receiver-guard' $<)" = 1 && test "$$(grep -c '^/\* END spotify-receiver-guard' $<)" = 1
	@awk '/^\/\* BEGIN spotify-receiver-guard/{on=1} on{print} /^\/\* END spotify-receiver-guard/{on=0}' $< > $@

$(OUT)/receiver_guard_test: $(HERE)/receiver_guard_test.c $(OUT)/receiver_guard.inc
	@$(CC) -O1 -std=gnu11 -Wall -Wextra -Werror -I$(OUT) -o $@ $<
# Receiver identity after a hand-off: the decision block from the shipping overlay/main.c, and its single wiring into
# the metadata loop (one probe call, the neutral copy fed to every surface, the real state kept for the 6 s check).
metadata: $(OUT)/local_metadata_test
	$(OUT)/local_metadata_test

$(OUT)/receiver_identity.inc: $(OVL)/main.c
	@test "$$(grep -c '^/\* BEGIN receiver-identity' $<)" = 1 && test "$$(grep -c '^/\* END receiver-identity' $<)" = 1
	@test "$$(grep -c 'int rid = rid_step(&g_rid, spotify_owns_audio(), spotify_source, st.have_track, st.path, playing);' $<)" = 1
	@test "$$(grep -c 'if(rid & RID_REFRESH) ipc_send_probe("02020008");' $<)" = 1
	@test "$$(grep -c 'ui_update(show);' $<)" = 1 && test "$$(grep -c 'songinfo_set(show);' $<)" = 1 && test "$$(grep -c 'npmenu_set(show->have_track ? show : NULL' $<)" = 2
	@test "$$(grep -c 'strcmp(st.path, g_play_initpath) != 0' $<)" = 1 && test "$$(grep -c 'ui_toast("Couldn.t start playback");   /\* early confirm' $<)" = 1
	@awk '/^\/\* BEGIN receiver-identity/{on=1} on{print} /^\/\* END receiver-identity/{on=0}' $< > $@

$(OUT)/local_metadata_test: $(HERE)/local_metadata_test.c $(OUT)/receiver_identity.inc
	@$(CC) -O1 -std=gnu11 -Wall -Wextra -Werror -I$(OUT) -o $@ $<
# a715 volume reply: the validator block from the shipping overlay/ipc.c, and its single wiring into parse_frame.
volume: $(OUT)/volume_reply_test
	$(OUT)/volume_reply_test

$(OUT)/volume_reply.inc: $(OVL)/ipc.c
	@test "$$(grep -c '^/\* BEGIN a715-volume-reply' $<)" = 1 && test "$$(grep -c '^/\* END a715-volume-reply' $<)" = 1
	@test "$$(grep -c 'int v = a715_volume(buf, n);' $<)" = 1 && test "$$(grep -c 'g_state.volume=v; g_state.volume_seq++;' $<)" = 2
	@awk '/^\/\* BEGIN a715-volume-reply/{on=1} on{print} /^\/\* END a715-volume-reply/{on=0}' $< > $@

$(OUT)/volume_reply_test: $(HERE)/volume_reply_test.c $(OUT)/volume_reply.inc
	@$(CC) -O1 -std=gnu11 -Wall -Wextra -Werror -I$(OUT) -o $@ $<
# The real overlay catalog_ipc.c (parser and request builders) against native-shaped fixtures.
parser: $(OUT)/catalog_parse_test
	$(OUT)/catalog_parse_test

$(OUT)/catalog_parse_test: $(HERE)/catalog_parse_test.c $(OVL)/catalog_ipc.c $(OVL)/catalog_ipc.h
	@$(CC) -O1 -std=gnu11 $(CAT_IPC) -Wall -Wextra -Werror -Wno-unused-function -Wno-missing-field-initializers -I$(OVL) -I$(UI) -o $@ $<
# The real overlay spotify_art.c + art.c + catalog_ipc.c against a scripted native socket and decoder executable.
# (Host: no /proc, so art.c's fd-closing fallback runs; SYS_getdents64 is only referenced on the /proc path.)
worker: $(OUT)/art_worker_test
	$(OUT)/art_worker_test

$(OUT)/art_worker_test: $(HERE)/art_worker_test.c $(OVL)/spotify_art.c $(OVL)/spotify_art.h $(OVL)/art.c $(OVL)/art.h $(OVL)/catalog_ipc.c $(OVL)/catalog_ipc.h
	@mkdir -p $(OUT)/art-stage
	@$(CC) -O1 -std=gnu11 -D_GNU_SOURCE -DSYS_getdents64=0 '-DSPOTIFY_ART_STAGE="$(OUT)/art-stage"' -Wall -Wextra -Werror -Wno-unused-function -Wno-deprecated-declarations -I$(OVL) -I$(UI) -o $@ $< -lpthread
# The real overlay diskos-artdec (host build, no address-space limit) on generated JPEG/PNG fixtures, plus a
# byte-for-byte check that the local-music art/saver modes are unchanged from the pinned base decoder.
artdec: $(OUT)/artdec-overlay $(OUT)/artdec-base
	@$(call fresh_fixture,python3 -I -B $(HERE)/artdec_test.py $(OUT)/artdec-overlay $(OUT)/artdec-base)

$(OUT)/artdec-overlay: $(OVL)/tools/diskos_artdec.c
	@$(CC) -O2 -Wall -Wextra -Werror -DARTDEC_NO_RLIMIT -I$(UI)/tools -o $@ $< -lm
$(OUT)/artdec-base: $(UP)/diskos_artdec.c
	@$(CC) -O2 -w -DARTDEC_NO_RLIMIT -I$(UI)/tools -o $@ $< -lm
# The real snapshot theme_kit.c styling pass over the real Spotify screen: textured root + flat-list kit.
theme: $(OUT)/theme_pass_test
	cd $(OUT) && ./theme_pass_test

$(OUT)/theme_pass_test: $(HERE)/theme_pass_test.c $(HERE)/host_seams.c $(OVL)/spotify_catalog.c $(PARTS) $(OVL)/spotify_keyboard.c $(OVL)/spotify_keyboard.h $(OVL)/spotify_art.h $(OVL)/catalog_ipc.h $(UI)/theme_kit.c $(LVGL_OBJS) $(GATE_OBJ)
	@$(CC) $(CFLAGS) -o $@ $(HERE)/theme_pass_test.c $(UI)/theme_kit.c $(LVGL_OBJS) $(GATE_OBJ) -lm
# Static: every local/output/source entry point gates on Spotify ownership before its first stock side effect.
gates:
	python3 -I -B $(HERE)/gate_order_test.py $(OVL) $(UP) $(HERE)/fixtures/r3-main.c
# The error layers, escalation and the real Restart SpotiDisc child (ui/spotify/trouble.c) against a fixture init
# script in a private stage directory: a fake clock, no device, socket or network.
trouble: $(OUT)/trouble_test
	$(OUT)/trouble_test $(abspath $(OUT))/trouble-stage
	@awk '/^int ui_theme_reload\(/{on=1} on&&/execv\(/{exit} on' $(OVL)/main.c | grep -q 'if(spotify_service_restarting())' \
	  && echo "theme reload holds while Restart SpotiDisc runs: PASS" || { echo "FAIL: ui_theme_reload does not wait for Restart SpotiDisc"; exit 1; }

$(OUT)/trouble_test: $(HERE)/trouble_test.c $(UI)/spotify/trouble.c $(UI)/spotify/trouble.h
	@mkdir -p $(OUT)/trouble-stage && chmod 700 $(OUT)/trouble-stage
	@$(CC) -O1 -std=gnu11 -Wall -Wextra -Werror -Wno-unused-function '-DTROUBLE_RESTART_SCRIPT="$(abspath $(OUT))/trouble-stage/S99-fixture"' -I$(UI) -o $@ $< -lpthread
# the mark's coverage masks are what its artwork gives (ui/tools/gen_product_mark.py)
mark:
	python3 -I -B $(UI)/tools/gen_product_mark.py --check
all: mark gate run guard metadata volume parser auth-status worker artdec theme gates trouble
.PHONY: all mark gate run guard parser worker artdec theme gates trouble

# Shared native serialization fixtures through the unchanged shipping C parser.
auth-status: $(OUT)/auth_status_test
	$(OUT)/auth_status_test $(UI)/../native/service/tests/fixtures/refused-status-default.json $(UI)/../native/service/tests/fixtures/logout-failed-status-default.json $(UI)/../native/service/tests/fixtures/refused-status-opt-in.json $(UI)/../native/service/tests/fixtures/logout-failed-status-opt-in.json

$(OUT)/auth_status_test: $(HERE)/auth_status_test.c $(OVL)/catalog_ipc.c $(OVL)/catalog_ipc.h
	@mkdir -p $(OUT)
	@$(CC) -O1 -std=gnu11 $(CAT_IPC) -Wall -Wextra -Werror -Wno-unused-function -I$(OVL) -I$(UI) -o $@ $<

.PHONY: auth-status

# The native v8.8 fixtures, read from native/service/tests/fixtures: default replies parse plain, detail replies only in
# reply to a STATUS that opted in ("detail":1), carrying exactly what they name.
diagnostic-status: $(OUT)/diagnostic_status_test
	$(OUT)/diagnostic_status_test $(UI)/../native/service/tests/fixtures

$(OUT)/diagnostic_status_test: $(HERE)/diagnostic_status_test.c $(OVL)/catalog_ipc.c $(OVL)/catalog_ipc.h
	@mkdir -p $(OUT)
	@$(CC) -O1 -std=gnu11 $(CAT_IPC) -Wall -Wextra -Werror -Wno-unused-function -I$(OVL) -I$(UI) -o $@ $<

all: diagnostic-status
.PHONY: diagnostic-status

# The real catalog_ipc.c against a threaded fake native on a real private socket: v8.8/v8.7/v8.6/v7 discovery, the
# byte-exact requests, c->path intact after every INFO chain, the optional detail INFO and each exchange's deadline.
discovery: $(OUT)/discovery_test
	$(OUT)/discovery_test

$(OUT)/discovery_test: $(HERE)/discovery_test.c $(OVL)/catalog_ipc.c $(OVL)/catalog_ipc.h
	@mkdir -p $(OUT)
	@$(CC) -O1 -std=gnu11 $(CAT_IPC) -Wall -Wextra -Werror -Wno-unused-function -I$(OVL) -I$(UI) -o $@ $< -lpthread

all: discovery
.PHONY: discovery

# AddressSanitizer + UndefinedBehaviorSanitizer, with overlap_wrap.h force-included: every snprintf aborts if its
# destination overlaps a %s source (the class of bug macOS tolerates and the DISC's libc does not: the empty socket path).
# The parsers, the gate, the trouble module, the discovery test, the artwork worker and the whole screen (geometry_test; LVGL itself stays
# uninstrumented) are rebuilt into $(OUT)/san and run. Any finding aborts the run.
SAN := -O1 -g -fno-omit-frame-pointer -fsanitize=address,undefined -fno-sanitize-recover=all -include $(HERE)/overlap_wrap.h
SAN_ENV := ASAN_OPTIONS=detect_leaks=0:abort_on_error=1 UBSAN_OPTIONS=print_stacktrace=1
SAN_TESTS := $(addprefix $(OUT)/san/,gate_test catalog_parse_test diagnostic_status_test auth_status_test trouble_test discovery_test geometry_test art_worker_test)
FIXTURES := $(UI)/../native/service/tests/fixtures
sanitize: $(SAN_TESTS)
	$(SAN_ENV) $(OUT)/san/gate_test
	$(SAN_ENV) $(OUT)/san/catalog_parse_test
	$(SAN_ENV) $(OUT)/san/diagnostic_status_test $(FIXTURES)
	$(SAN_ENV) $(OUT)/san/auth_status_test $(FIXTURES)/refused-status-default.json $(FIXTURES)/logout-failed-status-default.json $(FIXTURES)/refused-status-opt-in.json $(FIXTURES)/logout-failed-status-opt-in.json
	$(SAN_ENV) $(OUT)/san/trouble_test $(abspath $(OUT))/san/trouble-stage
	$(SAN_ENV) $(OUT)/san/discovery_test
	cd $(OUT)/san && $(SAN_ENV) ./geometry_test
	$(SAN_ENV) $(OUT)/san/art_worker_test
	@echo "sanitize (ASan, UBSan, snprintf overlap): PASS"

$(SAN_GATE_OBJ): $(UI)/spotify_gate.c $(UI)/spotify_gate.h $(UI)/catalog_ipc.h $(HERE)/overlap_wrap.h
	@mkdir -p $(OUT)/san
	@$(GATE_CC) $(SAN) -c -o $@ $<
$(OUT)/san/gate_test: $(HERE)/gate_test.c $(HERE)/overlap_wrap.h $(UI)/catalog_ipc.c $(UI)/spotify_gate.h $(UI)/catalog_ipc.h $(SAN_GATE_OBJ)
	@$(GATE_CC) $(SAN) $(CAT_IPC) -I$(UI) -o $@ $< $(UI)/catalog_ipc.c $(SAN_GATE_OBJ)
$(OUT)/san/%_test: $(HERE)/%_test.c $(HERE)/overlap_wrap.h $(OVL)/catalog_ipc.c $(OVL)/catalog_ipc.h
	@mkdir -p $(OUT)/san
	@$(CC) $(SAN) -std=gnu11 $(CAT_IPC) -Wall -Wextra -Werror -Wno-unused-function -Wno-missing-field-initializers -I$(OVL) -I$(UI) -o $@ $< -lpthread
$(OUT)/san/trouble_test: $(HERE)/trouble_test.c $(HERE)/overlap_wrap.h $(UI)/spotify/trouble.c $(UI)/spotify/trouble.h
	@mkdir -p $(OUT)/san/trouble-stage && chmod 700 $(OUT)/san/trouble-stage
	@$(CC) $(SAN) -std=gnu11 -Wall -Wextra -Werror -Wno-unused-function '-DTROUBLE_RESTART_SCRIPT="$(abspath $(OUT))/san/trouble-stage/S99-fixture"' -I$(UI) -o $@ $< -lpthread
$(OUT)/san/art_worker_test: $(HERE)/art_worker_test.c $(HERE)/overlap_wrap.h $(OVL)/spotify_art.c $(OVL)/spotify_art.h $(OVL)/art.c $(OVL)/art.h $(OVL)/catalog_ipc.c $(OVL)/catalog_ipc.h
	@mkdir -p $(OUT)/san/art-stage
	@$(CC) $(SAN) -std=gnu11 -D_GNU_SOURCE -DSYS_getdents64=0 '-DSPOTIFY_ART_STAGE="$(abspath $(OUT))/san/art-stage"' -Wall -Wextra -Werror -Wno-unused-function -Wno-deprecated-declarations -I$(OVL) -I$(UI) -o $@ $< -lpthread
$(OUT)/san/geometry_test: $(HERE)/geometry_test.c $(HERE)/overlap_wrap.h $(PARTS) $(OVL)/local_handoff.c $(OVL)/spotify_catalog.c $(OVL)/catalog_ipc.h $(HERE)/lv_conf.h $(LVGL_OBJS) $(SAN_GATE_OBJ)
	@mkdir -p $(OUT)/san
	@$(CC) $(CFLAGS) $(SAN) -o $@ $(HERE)/geometry_test.c $(UI)/font_icons_20.c $(UI)/font_icons_28.c $(LVGL_OBJS) $(SAN_GATE_OBJ) -lm
all: sanitize
.PHONY: sanitize

# The README screenshots (showcase.c): the same screen and seam as geometry_test, with invented names and drawn covers.
# Built and run with the tests: it fails when a step of its script no longer works on the screen. It does not check
# that docs/images was redrawn; scripts/readme-shots.py does that by hand.
showcase: $(OUT)/showcase/showcase
	cd $(OUT)/showcase && ./showcase

$(OUT)/showcase/showcase: $(HERE)/showcase.c $(HERE)/geometry_test.c $(PARTS) $(OVL)/local_handoff.c $(OVL)/local_handoff.h $(OVL)/spotify_catalog.c $(OVL)/spotify_catalog.h $(OVL)/product.h $(OVL)/catalog_ipc.h $(OVL)/screens.h $(HERE)/lv_conf.h $(LVGL_OBJS) $(GATE_OBJ)
	@mkdir -p $(OUT)/showcase
	@$(CC) $(CFLAGS) -o $@ $(HERE)/showcase.c $(UI)/font_icons_20.c $(UI)/font_icons_28.c $(LVGL_OBJS) $(GATE_OBJ) -lm
all: showcase
.PHONY: showcase

# The microSD app (ui/sd_app.h): its real adapters, the shipping screen, IPC and artwork worker, linked as `make riffnook-ui`
# links them (a missing adapter fails the link), on a memory display with a scripted pointer. Only sd_app.c, the Linux
# device loop, is left to the cross build.
SD_APP := $(addprefix $(UI)/,sd_adapters.c spotify.c spotify_ipc.c catalog_ipc.c spotify_catalog.c art.c theme_kit.c \
  font_icons_20.c font_icons_28.c font_intl_14.c font_intl_16.c font_intl_18.c font_intl_20.c font_cjk_extra_16.c)
sd-app: $(OUT)/sd_app_test
	@$(call fresh_fixture,cd $(OUT) && ./sd_app_test)

$(OUT)/sd_app_test: $(HERE)/sd_app_test.c $(SD_APP) $(PARTS) $(UI)/sd_app.h $(UI)/spotify_art.c $(HERE)/lv_conf.h $(LVGL_OBJS) $(GATE_OBJ)
	@$(CC) $(filter-out -DDISKOS_HOST,$(CFLAGS)) $(CAT_IPC) -DRIFFNOOK_SD_APP -DSYS_getdents64=0 '-DSD_VOLUME_DIR="sd-volume"' -Wno-deprecated-declarations \
	  -o $@ $(HERE)/sd_app_test.c $(SD_APP) $(LVGL_OBJS) $(GATE_OBJ) -lm -lpthread
# every scene again in the microSD app's own words
sd-geometry: $(OUT)/sd/geometry_test
	cd $(OUT)/sd && ./geometry_test
$(OUT)/sd/geometry_test: $(HERE)/geometry_test.c $(PARTS) $(OVL)/local_handoff.c $(OVL)/local_handoff.h $(OVL)/spotify_catalog.c $(OVL)/spotify_catalog.h $(OVL)/product.h $(OVL)/spotify_keyboard.c $(OVL)/spotify_keyboard.h $(OVL)/catalog_ipc.h $(OVL)/screens.h $(HERE)/lv_conf.h $(LVGL_OBJS) $(GATE_OBJ)
	@mkdir -p $(@D)
	@$(CC) $(CFLAGS) -DRIFFNOOK_SD_APP -o $@ $(HERE)/geometry_test.c $(UI)/font_icons_20.c $(UI)/font_icons_28.c $(LVGL_OBJS) $(GATE_OBJ) -lm
all: sd-app sd-geometry
.PHONY: sd-app sd-geometry

# The real screen, client and socket code, driven by a pointer against the native service's synthetic paging fixture.
# scripts/test-native.sh runs it in its container as `catalog_touch_test browse <instance>`; here it is only built, and
# told apart from a bad call, which it refuses before it opens anything.
touch: $(OUT)/catalog_touch_test
	@for bad in "" "browse" "stop 0123456789abcdef0123456789abcdef" "browse not-an-instance" "browse 0123456789abcdef0123456789abcdef more"; do \
	  $(OUT)/catalog_touch_test $$bad 2>/dev/null; test $$? = 2 || { echo "FAIL: catalog_touch_test accepted '$$bad'"; exit 1; }; done
	@echo "catalog touch client: built, refuses bad arguments: PASS"

$(OUT)/catalog_touch_test: $(HERE)/catalog_touch_test.c $(HERE)/host_seams.c $(OVL)/spotify_catalog.c $(OVL)/spotify_catalog.h $(PARTS) $(OVL)/spotify_art.h $(OVL)/catalog_ipc.c $(OVL)/catalog_ipc.h $(UI)/theme_kit.c $(HERE)/lv_conf.h $(LVGL_OBJS) $(GATE_OBJ)
	@$(CC) $(CFLAGS) $(CAT_IPC) -o $@ $(HERE)/catalog_touch_test.c $(OVL)/catalog_ipc.c $(UI)/theme_kit.c $(UI)/font_icons_20.c $(UI)/font_icons_28.c $(LVGL_OBJS) $(GATE_OBJ) -lm
all: touch
.PHONY: touch
