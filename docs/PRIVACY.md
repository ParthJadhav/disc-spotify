# Riffnook | Privacy and support

Read this before installing or signing in. Riffnook is an unofficial client
for the SNOWSKY DISC. It needs Spotify Premium and Wi-Fi. Spotify can change
or restrict access. Only sign in on a player you control.

## microSD preview on V2.73

The app uses the networks saved on the DISC and may contact pool.ntp.org to set the clock.
Your saved sign-in stays on the player. Sign out in Riffnook before uninstalling, lending
or selling the device. Removing the card or uninstalling in App management leaves that data in place.
Only install trusted files and keep the card under your control.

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
use your account. Anyone holding a signed-in DISC can play music and change
your Liked Songs.

Recent tracks on DISC are held in memory until sign-out or service exit.
The service keeps a small diagnostic log until reboot. Settings and update
records can persist. Signing out does not clear Wi-Fi settings, erase all
logs, delete your Spotify account or remove your history at Spotify.

## How do I remove my sign-in before lending, selling or restoring?

1. From Spotify Home, open Settings, then Spotify account.
2. Choose Sign out and confirm Sign out. This works offline. If the player
   shows "Saved sign-in refused", use Sign out on that screen too.
3. If you see "Couldn't sign out", choose Try again. With Wi-Fi connected,
   check that you return to "Listen on DISC" without signing in again.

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
