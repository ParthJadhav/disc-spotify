/* SPDX-License-Identifier: GPL-3.0-or-later */
#ifndef DISC_SPOTIFY_PATHS_H
#define DISC_SPOTIFY_PATHS_H
/* The service's state directory on the DISC. firmware/init/S99disc_spotify creates it (DATA=) and native serves its
 * catalog socket there; installed devices depend on this path, so it never changes. */
#define DISC_SPOTIFY_DIR "/usr/data/disc-spotify"
#define DISC_SPOTIFY_CATALOG_SOCKET DISC_SPOTIFY_DIR "/catalog.sock"
#define DISC_SPOTIFY_UI_SETTINGS DISC_SPOTIFY_DIR "/ui-settings"
#endif
