# Production readiness: the Spotify integration

Assessed 19 October 2026 against native `6102d875` sources in `native/`. This is an engineering and policy review, not
legal advice. Read it together with [LICENSING.md](LICENSING.md) (terms, trademarks, commercial sale) and
[BUSINESS.md](BUSINESS.md) (pricing). Request rates below are estimated from the code, not measured on devices.
No device, account or network capture was used.

## Engineering update, 12 December 2026

The findings below describe the October revision. For current retry behavior,
account refusals and the limits of the host evidence, see the
[December candidate](research/fleet-readiness.md). The
[init script now supervises native](UPDATING.md#native-oom-recovery-limit).
The October claims about fatal recovery errors, missing jitter and manual
restart after every exit are historical. The new tests do not establish
provider approval, account compatibility or available request capacity.

Installers now include [data handling, sign-out and support guidance](PRIVACY.md).
A public privacy policy still needs owner review. [Spotify's sign-out guide](https://support.spotify.com/us/article/how-to-log-out/)
excludes some devices from remote sign-out. Remove the saved login on the
DISC itself before handing it over.

The [offline troubleshooting guide](SUPPORT.md) reflects the pre-release
build. There is no live status feed or remote switch for the integration.

## Verdict

**Not ready for thousands of users, and the main blocker is not technical scale.** The service talks to Spotify as
if it were the Spotify desktop client:

- it uses the desktop client's own client ID;
- it calls Spotify's private access-point, Login5, spclient, pathfinder and color-lyrics endpoints;
- it runs on a device Spotify has not approved.

None of this is licensed under the Developer Terms. No published Spotify program turns it into something that is:

- **Registering our own client ID doesn't fix it.** Since August 2026, only the desktop client ID can turn a
  device-code token into a playback session.
- **The Web API can't stream audio**, and it is capped at 5 users unless the publisher is an organisation with 250k
  MAU.
- **Spotify Soloist**, Spotify's new official headless client, doesn't run on MIPS.

So every user depends on Spotify continuing to tolerate librespot-style clients. Spotify can end that at any time,
for every device at once, without notice.

If the project ships anyway, it should ship as a free, unofficial, open-source community mod (see BUSINESS.md and
LICENSING.md). Several robustness gaps need fixing first: retry and fatal-error handling, Premium/error messages,
the update path, lyrics, and branding. They are ranked at the end.

**Blockers, in brief:**

1. No authorised way to stream (wrong client ID, private endpoints, unapproved device). This needs a decision by the
   project owner with legal advice, not more code.
2. Accounts created since about December 2025 reportedly can't play through librespot at all. A share of new users
   would fail on first use.
3. When Spotify changes something, the fix must reach every device within days. Today updates arrive only by microSD
   card.
4. A non-retryable error during session recovery (such as a 429, 401 or 403) ends the resident service. Nothing
   restarts it, so Spotify stays dead until reboot. Recovery also retries with no jitter, and in one path every
   1 s forever.
5. Free and other ineligible accounts get generic errors. Spotify's login-failure reasons are thrown away.
6. Lyrics come from a private endpoint serving licensed Musixmatch content, and the Spotify logo is used without
   permission.
7. No privacy policy, data-handling notice or support process exists.

## 1. Every way the code talks to Spotify

### 1.1 Client ID

There is one client ID: `65b708073fc0480ea92a077233ca87bd`. This is the public ID that librespot calls
`KEYMASTER_CLIENT_ID`, and it belongs to the **Spotify desktop client**. It is not an app registered to us. It is a
public identifier, not a secret, and no client secret exists anywhere.

| Where | What |
|---|---|
| `native/third_party/librespot/core/src/config.rs:6-8` | Keymaster (desktop), Android and iOS client IDs. `:39-42` picks keymaster for Linux. |
| `native/service/src/persistence.rs:12` | Hardcoded `CLIENT`. `:119` and `:216` refuse any other ID. |
| `native/service/src/service.rs:23`, `:207` | Advertised in INFO as `client_id` with `pairing_url:"https://accounts.spotify.com/pair"`. |
| `native/service/src/main.rs:272`, `native/service/src/enrollment.rs:1524` | "host_guard": the service refuses to start if `SessionConfig::default().client_id` isn't this ID. |
| `native/third_party/librespot/core/src/spclient.rs:184-194` | The client-token request sends the keymaster ID on Linux ("On Linux, we have to pass the old keymaster ID"). |
| `native/third_party/librespot/core/src/login5.rs:76-83` | Login5 uses the session's client ID for stored credentials. |
| `native/service/src/vault.rs:53-59` | The vault payload binds this client ID to the device ID, username and credentials. |

The service also presents itself as a Spotify client in other ways. These are client fingerprints:

- **Desktop version:** it claims Spotify desktop protocol `124200290` / `1.2.52.442`
  (`librespot/core/src/version.rs:23`).
- **User agent:** `Spotify/124200290 Linux/0 (librespot-<sha>)` (`librespot/core/src/http_client.rs:134-140`).
- **Platform:** `PLATFORM_LINUX_MIPS` in the AP handshake (`librespot/core/src/connection/handshake.rs:130`).
- **Search header:** `app-platform: Win32_x86_64` on search requests (`native/service/src/discovery.rs:141`).

### 1.2 Sign-in and tokens

1. **Device authorisation (RFC 8628).** The service POSTs to `https://accounts.spotify.com/oauth2/device/authorize`
   with that client ID and scopes `streaming user-read-private` (`native/service/src/flow.rs:25-27`, `:73-100`,
   called from `enrollment.rs:1622`).
   - The user opens `spotify.com/pair` on a phone; only that host is accepted (`flow.rs:213`).
   - The device then polls `https://accounts.spotify.com/api/token` with grant type
     `urn:ietf:params:oauth:grant-type:device_code` (`flow.rs:102-160`).
   - Polling uses the server's `interval`, accepted range 1–30 s (`flow.rs:204`). `slow_down` adds 5 s
     (`flow.rs:147`). The window is 240 s (`flow.rs:94`), with at most 240 polls (`flow.rs:24`).
   - This flow is not offered to third-party developers. Spotify only allows it for its own client IDs: desktop, TV
     and wearables (librespot PR #1745).
2. **Access point (AP) login.** The OAuth access token becomes `Credentials::with_access_token`, which logs in to an
   access point over the private Spotify protocol (`native/service/src/main.rs:320`, `persistence.rs:262`; AP
   resolved via `https://apresolve.spotify.com/` at `librespot/core/src/apresolve.rs:88`). The AP returns
   **reusable stored credentials**. Only these are saved. The OAuth token itself is not kept.
3. **Client token.** POST `https://clienttoken.spotify.com/v1/clienttoken` (`librespot/core/src/spclient.rs:153`),
   sent before every AP login (`main.rs:163-167`).
4. **Login5.** POST `https://login5.spotify.com/v3/login` (`librespot/core/src/login5.rs:67`) with the stored
   credentials. It produces the bearer token for every spclient and pathfinder request
   (`native/service/src/catalog.rs:435-445`, `discovery.rs:131-132`).
5. **Keymaster.** `hm://keymaster/token/authenticated` over Mercury (`librespot/core/src/token.rs:93`).
   - Only qualification modes use it (`account.rs:76-91`, `main.rs:368`).
   - The resident service doesn't use it (`CONTRACT-v8.md:265-271`), and Spotify has returned 403 for it since
     August 2025 (librespot #1532).

**Token types and scopes.** OAuth access token (`streaming user-read-private`, used once). AP reusable stored
credentials (long-lived, kept in the vault). Login5 bearer (short-lived, in memory). Client token (in memory).
No Web API library or playlist scopes are ever requested (`CONTRACT-v8.md:255-259`).

### 1.3 Web API (api.spotify.com) versus internal endpoints

**In production the resident service makes no Web API calls.** The only api.spotify.com call is `GET /v1/me`
(`native/service/src/account.rs:53`), and it runs only in the `--qualification-*` modes (`main.rs:312`, `:368`).
Everything else uses private endpoints:

| Feature | Endpoint | Code |
|---|---|---|
| Audio stream session, audio keys | AP TCP protocol (Mercury, audio-key packets) | `librespot/core/src/session.rs:250`, `audio_key.rs:93` |
| Audio file list | spclient `extended-metadata` with `AUDIO_FILES` extension | `librespot/core/src/spclient.rs:640-660` |
| CDN URL resolve | spclient `/storage-resolve/files/audio/interactive/{file}` | `librespot/core/src/spclient.rs:853` |
| Track/album/artist metadata | spclient POST `/extended-metadata/v0/extended-metadata` | `native/service/src/catalog.rs:519`, `metadata_wire.rs:268`, `library_browser.rs:569` |
| Liked Songs | spclient `/context-resolve/v1/spotify:user:{u}:collection` (root) and `/collection/v2/paging` | `catalog.rs:162`, `:623`, `library_browser.rs:564` |
| Save / unsave, liked state | spclient `/collection/v2/write`, `/collection/v2/contains` | `native/service/src/collection.rs:30` |
| Playlists (rootlist) | spclient `/playlist/v2/user/{u}/rootlist` | `library_browser.rs:545` |
| Playlist contents | spclient `/playlist/v2/playlist/{id}?from&length` | `library_browser.rs:558` |
| Playlist owner names (filter) | spclient `/user-profile-view/v3/profile/{owner}` | `native/service/src/library_filter.rs:240` |
| Search (v8.2) | POST `https://api-partner.spotify.com/pathfinder/v2/query`, GraphQL `searchDesktop` with persisted-query hashes copied from the open.spotify.com bundle | `native/service/src/discovery.rs:4-12`, `:129-150` |
| Search (legacy) | spclient `/context-resolve/v1/spotify:search:{q}` | `catalog.rs:162`, `CONTRACT-v8.md:459` |
| Radio after a list ends | spclient `/context-resolve/v1/autoplay` | `native/service/src/queue_provider.rs:184` |
| Lyrics | spclient `/color-lyrics/v2/track/{id}` (Musixmatch-provided) | `native/service/src/lyrics.rs:84-86` |
| Artwork | `https://i.scdn.co/image/{file_id}`, no auth, 384 KiB cache | `native/service/src/artwork.rs:17-19`, `:560-575` |

The search hashes rotate. A release must replace them when all four stop working (`discovery.rs:5-6`,
`CONTRACT-v8.md:460-461`). Recently played is local, so it makes no provider request.

The UI's Last.fm, LRCLIB and iTunes calls (`ui/lastfm.c`, `ui/lyrics.c`, `ui/netart.c`) belong to diskOS's local
player and don't touch Spotify data.

## 2. Spotify's developer rules (October 2026)

All sources were fetched on 19 Oct 2026. Items marked ✔ were rechecked directly against the source page.

- **Development mode: 5 users** ✔.
  - "Up to 5 authenticated Spotify users can use an app that is in development mode," each on the allowlist.
  - "The app owner must have a Spotify Premium account for apps in development mode to function"
    ([quota modes](https://developer.spotify.com/documentation/web-api/concepts/quota-modes)).
  - Introduced 6 Feb 2026, applied to existing apps from 9 Mar 2026
    ([blog](https://developer.spotify.com/blog/2026-02-06-update-on-developer-access-and-platform-security),
    [migration guide](https://developer.spotify.com/documentation/web-api/tutorials/february-2026-migration-guide)).
  - Since 23 Jul 2026 an account may hold up to 25 dev-mode client IDs, but **they share one quota bucket per
    developer account** ([blog](https://developer.spotify.com/blog/2026-07-23-web-api-quota-updates),
    [changelog](https://developer.spotify.com/documentation/web-api/references/changes/july-2026)).
- **Extended Quota Mode** ✔.
  - Since 15 May 2025 Spotify accepts applications only "from organizations (not individuals)".
  - Criteria: an established business entity; an active, launched service; "at least 250k MAUs"; availability in
    key Spotify markets; commercial viability; adherence to terms.
  - Process: apply from a company email after an approved Partner Application form, then a 4-step questionnaire.
    Review takes up to six weeks.
  - Sources: [quota modes](https://developer.spotify.com/documentation/web-api/concepts/quota-modes) and the
    [15 Apr 2025 blog](https://developer.spotify.com/blog/2025-04-15-updating-the-criteria-for-web-api-extended-access).
  - A DISC fleet of thousands is about two orders of magnitude below 250k MAU, and the project isn't an
    organisation.
- **Rate limits.**
  - Counted over a rolling 30-second window, **app-wide**. Over the limit, Spotify returns 429 with `Retry-After`.
  - Spotify publishes no numbers; extended mode is higher
    ([rate limits](https://developer.spotify.com/documentation/web-api/concepts/rate-limits)).
  - Since July 2026, a quota 429 says `"reason":"QUOTA_EXCEEDED"`.
- **Deprecations since November 2024.**
  - **27 Nov 2024:** new and dev-mode apps lost Related Artists, Recommendations, Audio Features/Analysis, Featured
    and Category playlists, 30-second previews, and algorithmic/editorial playlists in Get Playlist
    ([blog](https://developer.spotify.com/blog/2024-11-27-changes-to-the-web-api)).
  - **27 Nov 2025:** implicit grant and non-loopback HTTP redirects were removed.
  - **Supported OAuth flows** are Authorization Code, Authorization Code with PKCE and Client Credentials. There is
    **no device flow**.
  - **February 2026 (dev mode):**
    - batch `GET /tracks|albums|artists` removed;
    - new-releases, categories and artist top-tracks removed;
    - `/users/{id}/playlists` replaced by `/me/playlists`;
    - library endpoints merged into `/me/library`;
    - `/playlists/{id}/tracks` renamed `/items`, readable only for owned or collaborative playlists;
    - Search `limit` maximum cut to 10;
    - fields removed, including `popularity` and user `product`/`country`.
  - Sources: [Feb 2026 changelog](https://developer.spotify.com/documentation/web-api/references/changes/february-2026).
    I found no new date for applying these to existing dev-mode apps.
- **Using a client ID that isn't ours** ✔. [Developer Terms](https://developer.spotify.com/terms) §VI.1:
  - "You must use a separate Security Code for each SDA"; codes must not be disclosed to anyone else.
  - Client IDs are Security Codes, so the desktop client's ID is one Spotify never issued to us.
  - §IV.2.4(c) bans obtaining credentials except through means the Platform provides.
  - §IV.2.1(b) bans reverse-engineering the Platform.
  - §II.1 licenses use only on "Approved Devices": desktops, laptops, tablets, mobiles, or devices Spotify approves
    in writing.
  - [Developer Policy](https://developer.spotify.com/policy) §IV.1 limits music streaming to Premium. §IV.2 bans
    commercial use of streaming apps. §III.11 bans products that replicate a core Spotify experience. See
    LICENSING.md §3.2.
- **Official routes for hardware.**
  - **Commercial Hardware / eSDK:** "available only for approved partners", organisations only, with NDA and
    certification ([commercial hardware](https://developer.spotify.com/documentation/commercial-hardware)).
  - **Spotify Soloist** ✔, launched 13 Aug 2026
    ([blog](https://developer.spotify.com/blog/2026-08-13-introducing-spotify-soloist)).
    - It is an official headless Connect client for Linux / Raspberry Pi. It needs PipeWire or PulseAudio.
    - "Each Spotify Soloist user must generate their own key," from a Premium account. "Do not share it… or include
      it in distributed scripts"
      ([auth](https://developer.spotify.com/documentation/soloist/concepts/authentication)).
    - The getting-started page reportedly lists AArch64/ARMv7/x86_64 builds that expire after 90 days and must not
      be redistributed. I didn't recheck that.
    - **It doesn't fit the DISC:** no MIPS build, no redistribution, one key per user.
- **Many devices sharing one client ID.**
  - Web API limits and quotas are per app (and now per developer account), so every device draws on one budget.
  - Revoking the ID or disabling the app takes all devices down at once, and the owner is responsible for everything
    done with the codes (Terms §VI.1).
  - Real case: in 2025–2026 ncspot's shared ID hit fleet-wide 429s, fixed by users switching to a personal ID
    ([ncspot #1867](https://github.com/hrkfdn/ncspot/issues/1867), [#1757](https://github.com/hrkfdn/ncspot/issues/1757)).
  - We share the desktop ID with all of Spotify's own desktop users, so Web-API-style quota exhaustion is unlikely.
    The risk is **classification**: our traffic is identifiable (section 1.1) and can be blocked as a class.
- **Recent enforcement against librespot.**
  - Password login ended in September 2024 (#1330).
  - Anonymous web tokens were killed in March 2025 (#1475).
  - Keymaster has returned 403 since August 2025 (#1532).
  - Audio-key failures appeared on new accounts from about December 2025 (#1649, still open).
  - ✔ Since about 10 Aug 2026, Login5 rejects stored credentials minted from a non-desktop client ID. The
    go-librespot maintainer called this "structural and definitive"
    ([go-librespot #364](https://github.com/devgianlu/go-librespot/issues/364), librespot #1737).
  - A Login5 503 outage hit on 29 Sep 2026 (#1771).
  - Issues are at https://github.com/librespot-org/librespot/issues/.
- **Lyrics and artwork.**
  - There is no public lyrics API, and lyrics are Spotify Content (Terms §II). Using color-lyrics means using a
    private endpoint for licensed third-party text.
  - The [design guidelines](https://developer.spotify.com/documentation/design) say "Don't crop the artwork" and
    don't overlay controls on it. A full round mask on a 360×360 circle arguably crops it; a square of about
    254 px inscribed in the circle doesn't.
  - Policy §II.4–5 requires Spotify attribution and a link back for metadata and art.

## 3. Scale: thousands of devices

### 3.1 Requests per device (from the code)

There is no server of ours in the path, and none exists in the repo. Every device talks to Spotify directly. The
UI's 1 Hz STATUS poll (`ui/spotify_catalog.c:580`) and artwork 5 Hz pending poll (`ui/spotify_art.c:38`) go to the
**local** Unix socket and never reach the network.

| Activity | Spotify requests | Notes |
|---|---|---|
| Idle, signed in | about 0 HTTP | Persistent AP TCP session with server keep-alive pings. Login5/client tokens refresh on demand, not on a timer. No background polling. |
| Sign-in | 1 authorize + about 48 polls at 5 s (240 s maximum) + client token + apresolve + AP + Login5 | Follows `interval` and `slow_down` (`flow.rs:102-160`). |
| Each track played | about 5–8 (metadata, AUDIO_FILES, storage-resolve, audio key over AP, CDN range fetches, one artwork, collection contains) | About 2 per minute during continuous playback. Queue windows add 1 per 20 tracks; radio adds 1 or more at list end. |
| Browse one page | 1–3 (`library_browser.rs:32` budget) | Back uses the cache: no request. |
| Search | 1–4 (one per hash until one answers) | All 4 when hashes have rotated: 4× waste on every search until a release. |
| Library filter scan | up to about 31 for 2,000 liked tracks, plus up to 8 profile lookups | 10-minute cache (`library_filter.rs:2-4`, `CONTRACT-v8.md:780-791`). spotify-player users hit 429s loading 4,000+ liked tracks. |
| Lyrics | 1 per track opened, no retry | `lyrics.rs`; 429 shows as `error`. |
| Session recovery | about 3–4 per attempt (client token, AP, Login5; apresolve cached) | See 3.2. |

**Fleet estimate.** Take 5,000 devices with 30% playing at peak: 1,500 × about 2 requests a minute is about 50
requests per second fleet-wide. That is tiny next to Spotify's desktop traffic. Raw volume isn't the risk. Per-account
limits (audio-key throttling on fast skipping, librespot #1319) and per-IP limits for users behind shared NAT matter
more than fleet volume.

librespot also limits HTTP per domain to 300 calls per 30 s (`librespot/core/src/http_client.rs:39-41`). It honours
`Retry-After` only up to 10 s (`:363-372`). Most service calls use `request_fut`, which never retries 429
(`spclient.rs:666`, `flow.rs:299`).

### 3.2 Retry and backoff behaviour (`native/service/src/session_recovery.rs`)

- **Delay schedule.** `next_delay` doubles from 1 s and caps at 30 s (`session_recovery.rs:450-452`). Retries are
  unlimited (`CONTRACT-v8.md:832`).
- **Resets to 1 s.** The supervisor resets the delay whenever the previous epoch authenticated or was woken early
  (`enrollment.rs:3965-3966`). Early wake comes from a route appearing, a wall-clock step over 30 s, or
  `recovery_retry` (`session_recovery.rs:344-357`).
- **No jitter.** Every device follows the same 1, 2, 4, 8, 16, 30… schedule.
  - After a Spotify-wide outage, devices sitting at the 30 s cap all retry within one 30 s window. 5,000 × 4
    requests over 30 s is about 670 requests per second.
  - Anything that wakes many devices together (an ISP outage ending, an NTP step after a regional power cut) lines
    them up at 1 s.
  - Modest in absolute terms, but synchronised retry storms are exactly what gets clients flagged.
- **Tight loop on "authenticated, then dropped".** If a session authenticates and is then invalidated, the next
  delay is always 1 s. The `invalid_many` fixture asserts every delay is 1 s (`session_recovery.rs:964`). If Spotify
  starts dropping these sessions right after login, each device would retry about every 1–2 s, about 2–4 requests per
  second, forever. With 5,000 devices that is about 10–20k requests per second. **This is the pattern most likely to
  get IPs or accounts blocked.**
- **What counts as retryable.** Only kinds 4 (deadline) and 14 (unavailable), and only in the
  `client_token|access_point|login5|enrollment_auth` phases (`session_recovery.rs:425-427`, `main.rs:41-51`).
  - Never retryable: HTTP 429 (kind 8, `http_client.rs:86`), 401 (kind 16), 403 and AP `LoginFailed` (kind 7,
    `librespot/core/src/connection/mod.rs:46-51`).
  - During recovery those errors return `Err` from the epoch (`enrollment.rs:2020`). The `?` in `supervise_epochs`
    (`enrollment.rs:3945`) then ends the resident service, and S99 has "no supervisor or automatic restart"
    (`firmware/init/S99disc_spotify:2`).
  - **So one 429 from Login5 at the wrong moment leaves Spotify down until the user reboots.** A revoked or
    ineligible account probably fails the same way on every boot. Sign Out works over the socket, which is gone,
    so the user may have no way to reach it. This comes from reading the code and needs a fixture to confirm.
- **Login5 internal retry.** It retries `TIMEOUT` / `TOO_MANY_ATTEMPTS` itself, a bounded number of times
  (`librespot/core/src/login5.rs:110-125`).

### 3.3 Chance of 429s or bans

| Risk | Likelihood | Effect |
|---|---|---|
| Spotify blocks the desktop-ID-from-librespot pattern (as it did with keymaster in Aug 2025 and Login5 in Aug 2026) | Real; it has happened twice in 14 months | **Every device stops at once.** Shipping a fix takes an SD-card update, and a fix may not exist. |
| Audio-key refusal on new or some accounts (librespot #1649) | Already happening, scope unknown | Those users can never play. Looks like our bug. |
| Persisted search hashes rotate | Certain, every few months (`discovery.rs:5`) | Search breaks for everyone until a release. |
| Per-account audio-key or 429 throttling (fast skipping, big libraries) | Medium | Errors on single tracks. Fatal if it hits Login5 during recovery (3.2). |
| Account action against users (Spotify User Guidelines) | Low but non-zero, outside our control | The user loses their Spotify account. Must be disclosed. |
| Fleet-wide Web API quota (shared ID) | N/A today | We make no Web API calls in production. Would become real if we register our own ID and move features to it. |

### 3.4 If Spotify revokes or blocks the client ID

We can't stop it or switch to something else:

- The ID isn't ours.
- There is no fallback ID. Android, iOS and personal IDs fail the device-code flow or Login5 since August 2026.
- Every device's vault binds this client ID (`vault.rs:53-59`, `persistence.rs:119`), so changing it would also need
  every user to sign in again.

On the device, blocking shows up as one of these:

- AP `LoginFailed(ApplicationBanned | BadCredentials)`, reported as kind 7;
- Login5 or client-token 4xx;
- device-authorize `invalid_client`.

Under today's fatal handling, the service would exit on every boot.

**Needed:** a clear "Spotify sign-in is unavailable for this app" state, a sign-out that works offline, and a
project status page. Plan for this as a possible end state, not a temporary outage.

### 3.5 Do we need a server?

There is none today, and Spotify doesn't need one: tokens stay on the device, and all traffic goes straight to
Spotify. **Don't add a server that proxies or holds Spotify credentials.** It would centralise account secrets,
make us a much clearer target under the Terms, and become a single point of failure.

A **static, signed, read-only manifest** would be worth having, for example a JSON file on GitHub Releases or Pages.
It could carry:

- the latest version and a minimum supported version;
- a "Spotify integration currently broken, see status page" flag;
- refreshed search hashes.

Without it, every break waits on users finding and copying an SD-card file. It needs a small Wi-Fi fetch added to
the updater (`docs/UPDATING.md` "Download hook").

## 4. What production needs on the app side

### 4.1 Our own client ID

- **Registering one is necessary but won't unblock streaming.** We would need it for any Web API feature, for a
  partner conversation with Spotify, and to stop using an ID Spotify never issued to us.
- **Swapping it into this stack breaks it.** Device-code sign-in at spotify.com/pair only accepts Spotify's own IDs
  (librespot PR #1745). Login5 rejects stored credentials minted from other IDs (go-librespot #364).
- **A Web API "remote control" mode** (the DISC as a controller for the phone) would be legitimate but limited to 5
  users. Extended mode is out of reach (section 2).
- **Do not** ask users to register their own client IDs or Soloist keys as a workaround. Soloist forbids shared keys,
  and per-user dev apps still can't stream on MIPS.
- **Realistic official route:** Spotify's Commercial Hardware / eSDK program through an organisation. FiiO / SNOWSKY
  as the device maker is the natural applicant, so we would approach them. It is unknown whether eSDK supports this
  SoC.

### 4.2 Quota application requirements

- legal organisation and a company email;
- an approved Partner Application;
- a launched service with at least 250k MAU in key markets;
- commercial viability;
- a review of up to 6 weeks.

We meet none of these. It isn't a near-term path.

### 4.3 Privacy policy, terms and data handling

- **Privacy policy.** Data stays on the device: no account data leaves it except to Spotify, and there is no server
  of ours. It should cover:
  - what is stored: the vault with reusable Spotify credentials, the device ID and username; a local recently-played
    list; logs;
  - how to erase it (Sign out erases the vault, `enrollment.rs:3950-3955`);
  - how to secure the Spotify account if the device is lost, including the limits of remote sign-out.
- **Token storage is honest but weak.**
  - AES-256-GCM vault with `key.bin` beside it on the same UBIFS volume (`native/README.md` "Vault and scratch",
    `vault.rs:27`). Copying the volume or getting root gives an attacker the account session.
  - Disclose this. Keep Debug SSH out of public images (AGENTS.md). Make sure update bundles and log export never
    include `/usr/data/disc-spotify/vault`.
  - Repo check: no tokens, vault files, pair codes or private keys are committed.
    - `firmware/update/keys/development.pem` is a public key. Per `docs/UPDATING.md:158`, take it out of the trusted
      set before a production image.
    - The only "PRIVATE KEY" string is a malformed-input test literal in
      `native/third_party/disc-trust/src/lib.rs:73`.
- **Terms / disclaimer.** State that it is unofficial and not affiliated with Spotify or FiiO, that it needs Premium,
  and that using it may break Spotify's User Guidelines and risk the account. Give no warranty. Keep it free; see
  LICENSING.md §3 and BUSINESS.md.
- **Branding.** The Spotify logo (`ui/spotify_brand_icon.h`) was removed in October 2026. The UI shows the original
  Riffnook mark instead. Show the full square cover inside the circle. Keep "Spotify" in descriptive use only.

### 4.4 Premium checks and error UX

- **No Premium check exists.** The service never reads the account `type`. librespot only logs an error
  (`librespot/core/src/session.rs:399-404`, `:882`).
- **Login-failure reasons are lost.** AP failure reasons (`PremiumAccountRequired`, `BadCredentials`,
  `TravelRestriction`, `ApplicationBanned`; `librespot/core/src/connection/mod.rs:21-35`) all collapse to kind 7.
- **The UI shows only generic text**, such as "Couldn't connect. Try again." and "Spotify unavailable".
- **Needed:**
  1. Keep the `ErrorCode` and the account `type` attribute, and add fixed reason codes to STATUS (a protocol minor
     bump).
  2. Write copy for each reason: Premium required, sign-in rejected / sign in again, not available in your country,
     Spotify has blocked this app, Spotify is having problems.
  3. Add a "can't play on this account" state for audio-key refusals (#1649), separate from track errors.
  4. Make Sign out work without a live session.

### 4.5 Telemetry and crash reporting without account data

- Today there is only a boot-log crash handler (`ui/main.c:1618-1620`) and local event logs. ROADMAP F-8 (log export
  with no account data) isn't done.
- **Step 1:** export a log to the SD card with one tap. Include only allow-listed events: `phase`/`kind` codes,
  versions, uptime, `disc_search_v1` statuses. No usernames, track/playlist URIs, search queries, device ID or Pair
  codes.
- **Step 2 (optional):** opt-in anonymous counters to a static collector. That adds a server of ours, so it needs
  its own privacy terms.

### 4.6 Update channel

- **Today:** SD-card `.dspu` only, with signed bundles and rollback (`docs/UPDATING.md`). There is no Wi-Fi fetch and
  no in-app notice.
- **Why it matters:** Spotify-side breaks such as the August 2026 Login5 change or search-hash rotation hit every
  device on the same day.
- **Needed:**
  1. An "update available / minimum version" notice from the signed manifest (3.5).
  2. Staged download over Wi-Fi.
  3. A production signing key provisioned in the base image, with `development.pem` removed.
  4. A release process measured in days.

### 4.7 Support load

Expect most tickets to come from things we can't fix:

- free accounts;
- new-account audio-key failures;
- Spotify-side breaks;
- region limits;
- users afraid of account bans.

Budget for it:

- a status page and known-issues list;
- an FAQ covering Premium, unofficial status and account risk;
- issue templates that ask for the exported log;
- a policy that we don't debug account-specific Spotify refusals.

A paid tier would turn these into refund disputes (BUSINESS.md).

## 5. Ranked action list

**B = blocker** for any public release to thousands of users. **N = nice-to-have.**

| Rank | Item | Type | Owner |
|---|---|---|---|
| 1 | **Decide the distribution model with legal advice.** The current design can't be made compliant. Either ship a free, unofficial, open-source mod with clear risk disclosure, or pursue Commercial Hardware / eSDK through FiiO. Do not sell the streaming client. | B | Project owner |
| 2 | **Measure the new-account audio-key failure (#1649)** on several fresh and old Premium accounts in different regions. If new accounts can't play, say so before release or don't release. | B | Root session (device) |
| 3 | **Fix fatal-on-recovery.** Treat 429, 5xx and unknown statuses during recovery as retryable with backoff. Honour `Retry-After` beyond 10 s. Treat 401/403/`LoginFailed` as a terminal "sign in again / not allowed" *state*, not a process exit. Add a supervisor or self-restart with backoff. Make Sign out work offline. | B | Native |
| 4 | **Fix the retry pattern.** Add ±50% random jitter to every backoff. Enforce a minimum delay that grows when sessions keep dying right after login (`invalid_many`), for example 1 s → 5 min. Cap fleet-synchronised wakes with a random 0–30 s delay. | B | Native |
| 5 | **Premium and error UX** (4.4): keep AP/Login5 reason codes and account type; add copy for each reason; add a "this account can't play" state. | B | Native + UI |
| 6 | **Remove lyrics from production builds**, or keep them behind a default-off developer flag. Licensed Musixmatch text from a private endpoint is the most visible content-rights exposure. | B | Native + UI |
| 7 | **Branding:** Spotify logo removed (Oct 2026); show uncropped square art. | B | UI |
| 8 | **Privacy policy, disclaimer, data notice** (4.3), including vault weakness and how to revoke on Spotify's side. | B | Project owner |
| 9 | **Fast update path:** production signing key, signed manifest with minimum-version and broken flags, Wi-Fi download. Refreshing search hashes without a full release is optional. | B | Firmware |
| 10 | **Log export without account data** (F-8) and a support kit: FAQ, status page, issue templates. | B (light) | UI + docs |
| 11 | Register an organisation-owned Spotify developer account and app, for honest identification and partner talks. Don't wire it into playback (4.1). | N | Project owner |
| 12 | Make search cheaper: remember which hash worked last instead of trying all four each time. Pace library filter scans for very large libraries. | N | Native |
| 13 | Opt-in anonymous counters (needs a collector and privacy terms). | N | Later |
| 14 | ROADMAP N-7, a Spotify Connect target: same legal position, more AP surface. Hold until item 1 is decided. | N | — |

## Open questions

- What eSDK supports (SoC, OS, MIPS) and whether FiiO would apply. Only the partner program can answer.
- How common #1649 is among new accounts in October 2026. Needs live testing.
- Fatal-on-recovery for 429/401/403 is from reading the code (`enrollment.rs:2020`, `:3945`). Add a fixture to
  confirm before fixing.
- Soloist build expiry and redistribution rules were reported but not rechecked.
