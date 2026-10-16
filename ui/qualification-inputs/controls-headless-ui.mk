# Off-device Linux renderer only. Keeps native objects separate from MIPS objects.
UI := /work/build/diskos-ui
OUT := /work/build/ui-headless
TEST := /work/tests/spotify_headless.c
LV := $(sort $(shell find $(UI)/lvgl/src -name '*.c'))
OBJS := $(patsubst $(UI)/%.c,$(OUT)/%.o,$(LV))
CFLAGS := -O1 -std=gnu11 -D_GNU_SOURCE -DDISKOS_HOST -DLV_CONF_INCLUDE_SIMPLE -I$(UI) -ffunction-sections -fdata-sections $(EXTRA_CFLAGS)
all: $(OUT)/spotify-headless
$(OUT)/%.o: $(UI)/%.c
	@mkdir -p $(dir $@)
	$(CC) $(CFLAGS) -c $< -o $@
$(OUT)/spotify-headless: $(OBJS) $(UI)/spotify.c $(UI)/spotify_ipc.c $(UI)/catalog_ipc.c $(UI)/spotify_catalog.c $(UI)/kbinput.c $(TEST) $(UI)/spotify_json.h $(UI)/catalog_ipc.h
	$(CC) $(CFLAGS) -Wall -Wextra -Werror -Wl,--gc-sections $(TEST) $(UI)/spotify.c $(UI)/spotify_ipc.c $(UI)/catalog_ipc.c $(UI)/kbinput.c $(OBJS) -lm -lpthread -o $@
