# Riffnook privacy notice

12 December 2026 · Pre-release for the SNOWSKY DISC

**Sign out before lending, selling, servicing or restoring your DISC.**
Anyone who can use a signed-in player can browse your library, play music
and change your Liked Songs. Restoring stock firmware leaves the saved
sign-in on the player.

## Remove your saved sign-in

1. In the Spotify app on the DISC, open **Settings → Spotify account → Sign out**.
   If the player is reconnecting or has refused your login, use **Sign out**
   on that screen when available.
2. Confirm **Sign out**. If you see **Couldn't sign out**, assume the login
   remains and select **Try again**.
3. Look for **Listen on DISC**. Restart the player and check for that same
   welcome screen when you reopen the app. Keep the player if you cannot
   confirm removal.

**A refusal screen can leave the saved login in place.** Even a message
saying **Signed out** can mean Spotify refused the login. If your December
preview only offers **Sign in again** or **Use another account** after a
refusal, connect to Wi-Fi and select that option. This build removes the
refused login before requesting a fresh code. When the new code appears,
select **Cancel** without pairing. Restart and check for **Listen on DISC**.

Successful sign-out deletes the local saved credentials and their encryption
key. It leaves your Spotify account, library, listening history on Spotify,
Wi-Fi settings, Last.fm data and local music intact. Deleting files does not guarantee
secure erasure from flash storage or remove copies made earlier.

## If the player is lost or inaccessible

From a trusted device, follow [Spotify's account recovery steps](https://support.spotify.com/us/article/hacked-account-help/).
Review connected apps and [remove access](https://support.spotify.com/us/article/spotify-on-other-apps/)
where appropriate. Spotify describes [limits to signing out everywhere](https://support.spotify.com/us/article/how-to-log-out/).
We cannot confirm that a remote action disables this particular DISC.
Riffnook has no remote erase service.

## Where your data goes

- **Sign-in and playback.** Pair on Spotify's website using your own phone
  or computer. Never give a pairing code to someone offering support. The
  player connects directly to Spotify and its content providers. Requests
  can include your network address, device and account identifiers, searches,
  track selections and library changes. The project runs no account proxy.
  See [Spotify's privacy policy](https://www.spotify.com/legal/privacy-policy/)
  for how Spotify handles data.
- **On the DISC.** The player saves your Spotify username, device and client
  identifiers and reusable login information across restarts. It encrypts
  that information but stores the key alongside it. Someone with administrative
  access or a copy of the player data could reuse your sign-in. Keep debug
  access off for everyday use and treat backups as private.
- **During use.** The app keeps recent searches and a recent track list in
  memory. It uses temporary memory for audio and cover art. The album art
  display preference survives restarts. The audio helper sends sound to the
  receiver on the DISC and can announce a playback control service on local
  Wi-Fi, making the player visible to other devices on that network.
- **On your computer.** The installer builds the image locally. Choosing
  the download option contacts FiiO and caches the firmware zip. diskOS
  can keep installation records, logs and a stock system backup rebuilt
  from that zip. This backup does not include your personal files. Keep
  your own separate backup and keep firmware and images private.
- **Support.** The player keeps a short local service log in memory until
  reboot. Riffnook does not upload crash reports automatically. The optional
  [support report](SUPPORT.md#report-a-problem-without-sending-raw-logs)
  prints a summary for you to review. Share only what you intend to disclose.
  Treat anything posted to a public issue as public.

## Other player features

These diskOS settings operate separately from Spotify. In the player's
**Settings → Display** you can turn off the following lookups.

- **Weather on Home** defaults to on. The player contacts wttr.in at startup
  and periodically, using the location you set or an estimate based on your
  IP address. The request uses unencrypted HTTP. Turning it off stops future
  background lookups.
- **Online Lyrics** defaults to on. When you open lyrics for local music
  with none available on the player, diskOS can send the track title and
  artist to LRCLIB.
- **Online Album Art** defaults to off. If enabled, diskOS can search
  Apple's iTunes service by artist, album or track title for missing covers
  and cache the results on the memory card.

**Last.fm** is optional and off by default. Setup can use an unencrypted
web page on your local Wi-Fi. Use only a trusted network. When connected
and enabled, the player sends listening activity to Last.fm and queues
unsent tracks locally. **Disconnect** in Last.fm clears the session but
can leave app credentials and queued tracks on the player. Before a
transfer, account for these and other personal settings separately.
