# Riffnook | Privacy and support

Read this before installing or signing in. Riffnook is an unofficial client
for the SNOWSKY DISC. It needs Spotify Premium and Wi-Fi. Spotify can change
or restrict access. Only sign in on a player you control.

## What happens when I sign in?

Use https://spotify.com/pair on a trusted phone or computer. Only enter the
code shown on your own DISC. Never give anyone the code or your password.

The DISC connects directly to Spotify and its content services. Depending
on what you do, requests can include device identifiers, searches, tracks
you play, lyrics and artwork requests, and changes to your library.
Riffnook has no account relay. During playback, the DISC announces a
playback control service over Wi-Fi. That service accepts connections
only from the DISC itself.

## What stays on the DISC?

To reconnect after a restart, the player saves an encrypted sign-in,
including your username and a reusable credential. The means to decrypt it
are stored alongside it. Someone who can read the player's storage could
use your account. Anyone holding a signed-in DISC can browse your library,
play music and change your Liked Songs.

Recent tracks on DISC are held in memory until sign-out or service exit.
The service keeps a small diagnostic log until reboot. Settings and update
records can persist. Signing out does not clear Wi-Fi settings, erase all
logs, delete your Spotify account or remove your history at Spotify.

## How do I remove my sign-in before lending, selling or restoring?

1. From Spotify Home, open Settings, then Spotify account.
2. Choose Sign out and confirm Sign out. This works offline. If the player
   shows "Saved sign-in refused", use Sign out on that screen too.
3. If you see "Couldn't sign out", choose Try again. With Wi-Fi connected,
   check that you return to "Listen on DISC". Restart the player and
   check for that screen again before handing it over.

A refused login, powering off, updating or restoring stock firmware does
not remove the saved sign-in. Keep the DISC if you cannot confirm removal.
Sign out removes the local sign-in files but cannot guarantee a secure wipe.

## What if my DISC is lost?

Use a trusted device to secure your account, sign out everywhere and review
connected apps. Remove access for unfamiliar apps. Spotify excludes some
devices from remote sign-out. We cannot confirm that it ends this session
and it cannot erase files on the missing DISC.

https://support.spotify.com/us/article/how-to-log-out/
https://support.spotify.com/us/article/hacked-account-help/

## What about other player features?

Signing out of Spotify leaves other diskOS services and local music alone.
You can change the following options in the player's Settings > Display.

- Weather on Home is on by default. It contacts wttr.in over unencrypted
  HTTP using your chosen location or an estimate based on your IP address.
- Online Lyrics is on by default. Opening missing lyrics for local music
  can send the track title and artist to LRCLIB.
- Online Album Art is off by default. Enabling it can send artist, album
  or track names to Apple's iTunes service for missing covers and save
  the results on the memory card.

Last.fm is optional and off by default. Its setup page uses unencrypted
local Wi-Fi traffic. Use a trusted network. When enabled and connected,
it sends listening activity to Last.fm and queues unsent tracks locally.
Disconnecting Last.fm can leave app credentials and queued tracks on the
player. Check these separately before a handoff.

## What stays on my computer?

The installer builds the image locally. If you choose Download from FiiO,
it caches the official zip in ~/.disc-spotify/firmware by default. Keep
firmware, backups, install records and flash logs private. The default
diskOS data folder is ~/Library/Application Support/diskos-installer on
macOS or ~/.local/share/diskos-installer on Linux.

## How can I report a problem?

No debug access is needed. Riffnook does not automatically send a support
report. Share only these details after reviewing them.

- Version from Settings > About Riffnook or the installer filename
- Step that failed, whether Wi-Fi was connected and any short error label
- What you expected and what happened, without personal details

Leave out pairing codes, account details, screenshots, file paths, raw
logs and firmware. Never repeat a firmware write just to reproduce a fault.
