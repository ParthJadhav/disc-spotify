# Riffnook privacy notice

12 December 2026 · Pre-release for the SNOWSKY DISC

**Sign out before lending, selling, servicing or restoring your DISC.**
Anyone who can use a signed-in player can browse your library, play music
and change your Liked Songs. Restoring stock firmware leaves the saved
sign-in on the player.

## Remove your saved sign-in

1. In the Spotify app on the DISC, open **Settings → Spotify account → Sign out**.
   If the player is reconnecting, use **Sign out** on the recovery screen when available.
2. Confirm **Sign out** and wait for the sign-in screen. If you see
   **Couldn't sign out**, assume the login remains. Select **Try again**.
   Keep the player until you can confirm removal.
3. Restart the player and reopen the app. Check that it asks you to sign in
   before handing it to someone else.

Successful sign-out deletes the local saved credentials and their encryption
key. It leaves your Spotify account, library, listening history on Spotify,
Wi-Fi settings and local music intact. Deleting files does not guarantee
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
