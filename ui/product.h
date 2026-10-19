/* SPDX-License-Identifier: GPL-3.0-or-later */
/* The product's user-facing name and disclaimer: change them here and every screen follows (docs/LICENSING.md 3.6).
 * "Spotify" stays where the text means the Spotify service or account ("Sign in to Spotify", "Spotify Premium").
 * Internal identifiers keep the legacy disc-spotify / DISC_SPOTIFY prefix (paths, socket, init scripts, env vars,
 * binaries, protocol fields): installed devices and the update path depend on them. */
#ifndef DISC_PRODUCT_H
#define DISC_PRODUCT_H
#define PRODUCT_NAME "SpotiDisc"
#define PRODUCT_DISCLAIMER PRODUCT_NAME " is an unofficial client for the SNOWSKY DISC. Requires Spotify Premium. " \
    "Not affiliated with or endorsed by Spotify or FiiO."
#endif
