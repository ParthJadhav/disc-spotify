# SPDX-License-Identifier: GPL-3.0-or-later
# Host build of flavor_render.c against a scratch COPY of a prepared flavor UI tree (never the pinned prepared output).
# Runs inside the Linux build container with a native gcc (GNU ld: --wrap); run.py drives it:
#   make -f flavor_render.mk UI=<copy>/ui FLAVOR=diskos|disco DRIVER=<this dir>/flavor_render.c
# Every flavor object (its LVGL, lv_conf.h, theme presets, fonts, screens, launcher, Home, hooks) is built from the
# copy with the flavor's own CFLAGS; catalog_ipc.o (the native socket client) and spotidisc_catalog.o are left out,
# because the driver includes spotidisc_catalog.c itself and scripts the cat_* replies.
UI ?= $(error set UI to the scratch copy's ui directory)
FLAVOR ?= $(error set FLAVOR)
DRIVER ?= $(error set DRIVER)
CROSS :=
include $(UI)/Makefile
FR := $(APP)/flavor_render_build
FR_CFG := -DCFG_PATH='"$(FR)/diskos.conf"' -DCFG_DIR='"$(FR)"' -DLEGACY_CONF='"$(FR)/legacy-none"' -DLEGACY_SWIPE='"$(FR)/swipe-none"'
FR_FLAG := $(if $(filter disco,$(FLAVOR)),-DFLAVOR_DISCO,-DFLAVOR_DISKOS)
FR_REPLACED := $(APP)/main.o $(APP)/config.o $(APP)/theme_kit.o $(APP)/catalog_ipc.o $(APP)/spotidisc_catalog.o
FR_OBJS := $(filter-out $(FR_REPLACED),$(OBJS)) $(FR)/main.o $(FR)/config.o $(FR)/theme_kit.o $(FR)/flavor_render.o
# diskOS links a static FreeType for the stock TTC; build the same sources for the host.
FR_LIBS := $(if $(filter diskos,$(FLAVOR)),$(NUI)/third_party/out/host/libfreetype.a) -lm -lrt -lpthread -lcrypt

$(FR):
	mkdir -p $@
$(FR)/main.o: $(APP)/main.c | $(FR)
	$(CC) $(CFLAGS) -Dmain=flavor_device_main -c $< -o $@
$(FR)/config.o: $(APP)/config.c | $(FR)
	$(CC) $(CFLAGS) $(FR_CFG) -c $< -o $@
$(FR)/theme_kit.o: $(APP)/theme_kit.c | $(FR)
	$(CC) $(CFLAGS) -DDISKOS_HOST -c $< -o $@
$(FR)/flavor_render.o: $(DRIVER) | $(FR)
	$(CC) $(CFLAGS) $(FR_FLAG) -DDISKOS_HOST -Wno-unused-function -Wno-unused-variable -c $< -o $@
$(NUI)/third_party/out/host/libfreetype.a:
	sh $(NUI)/third_party/build-freetype.sh host
$(FR)/flavor-render: $(FR_OBJS) $(if $(filter diskos,$(FLAVOR)),$(NUI)/third_party/out/host/libfreetype.a)
	$(CC) -pthread -o $@ $(FR_OBJS) $(FR_LIBS) -Wl,--wrap=sp_now_ms,--wrap=ui_spotify_source_ok,--wrap=theme_kit_for_active
flavor-render: $(FR)/flavor-render
.PHONY: flavor-render
