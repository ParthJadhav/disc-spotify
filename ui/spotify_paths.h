/* SPDX-License-Identifier: GPL-3.0-or-later */
#ifndef DISC_SPOTIFY_PATHS_H
#define DISC_SPOTIFY_PATHS_H
/* Unified resident service path for future firmware integration.
 * The qualified host actor still uses /private/catalog.sock; this header
 * does not establish production daemon startup or hardware qualification. */
#define DISC_SPOTIFY_CATALOG_SOCKET "/usr/data/disc-spotify/catalog.sock"
#endif
