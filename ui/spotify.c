/* SPDX-License-Identifier: GPL-3.0-or-later */
/* Native resident Spotify screen: catalog IPC owns this screen's actions. The screen draws its own
 * chord-safe header (Back at 84,34 and the SpotiDisc mark) on its own dark canvas, so it does not
 * use the kit header or the theme background. */
#include "spotify.h"
#include "spotify_catalog.h"
#include "screens.h"
static bool visible, sleeping;
void spotify_create(lv_obj_t *root) {
    visible=sleeping=false;
    spotify_catalog_create(root);
}
void spotify_visibility(bool value) {
    visible=value;
    spotify_catalog_visibility(visible&&!sleeping);
}
void spotify_screen_sleep(bool value) {
    sleeping=value;
    spotify_catalog_visibility(visible&&!sleeping);
    spotify_catalog_screen_off(sleeping);   /* after the visibility: a woken Spotify screen has already asked */
}
