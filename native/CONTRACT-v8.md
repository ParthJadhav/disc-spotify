# Native catalog protocol v8

This is the additive successor to the imported v7 contract. One JSON object per
Unix connection to `/usr/data/disc-spotify/catalog.sock`, terminated by LF, with
same-UID peer checks and a 750 ms exchange deadline. Accepted versions are 7 and
8; the socket echoes the requested version. INFO discovery may use v7. A new C
client uses v8 after INFO advertises a page larger than five. Existing C function
signatures and command enum values are retained; new commands append values.
The updated client also reads legacy v7 natives without the new capabilities.
An old, strict v7 client binary must be rebuilt with the updated parser before
using this service: it cannot parse additional INFO/STATUS fields. Fencing,
selection, cursor ownership, and completion evidence rules have not changed.

## Limits and capabilities

Requests: at most 511 bytes before LF. Responses: **32,767 JSON bytes**, plus LF;
`CAT_RESPONSE_MAX=32767`, response storage 32,768 bytes. The service enforces this
limit at the socket. Oversize responses close the connection, never truncate.
`CAT_PAGE_MAX=20` is the C allocation ceiling; use `client.page_size` for the
actual advertised window (defaults to 5 against a legacy native).

INFO is `{v,ok,accepted:false,error,info}`. A successful `info` contains:
`client_id` (the fixed native client), `pairing_url` (the fixed Spotify account
pair URL), `backend:"native"`, `instance_id` (32 lowercase hexadecimal bytes),
and `capabilities`. Values are integer feature versions, never booleans:

- `page:20`: track, library-entry, and art-row window maximum; offsets advance
  by 20. A nonterminal Search/Liked window has exactly 20 tracks. Library roots
  may yield an empty scanning window while bounded provider scans continue.
- `position:1`: playback includes the nominal audible estimate described below.
- `queue:1`, `shuffle:1`, `repeat:1`: only with `DISC_SPOTIFY_QUEUE=1`.
- `art:1`: only with `DISC_SPOTIFY_ART=1`.
- `save:1`: once signed in with queue enabled, unless a `save_forbidden`
  result has withdrawn it for this authenticated session (v8.2). Transient
  `save_unavailable` / `save_unconfirmed` failures leave it advertised.
- `search_categories:1`, `recent:1`: v8.2 discovery roots described below.
- `lyrics:1`, `seek:1`: v8.3 current-playback operations described below.
- `wifi_resume:1`: v8.4 bounded playback restore and optional reconnecting flag below.

Twenty rows amortize the IPC/UI paging overhead while keeping allocations
bounded. Names are UTF-8 truncated at code-point boundaries: title 128 bytes,
artist 96, query 96, context title 128. Control characters are removed from
provider display names; queries containing them are refused. UTF-8 itself is
not expanded by serde_json. Worst case is ASCII quote/backslash, expanding each
source byte to two JSON bytes. Each track is at most 541 serialized bytes
(including its array separator); each art row at most 94. A root entry is no
larger than a track. Conservatively reserving 4,096 bytes for all fixed state,
authorization, playback, context title, and context/now art gives
`20*(541+94)+4096 = 16796` bytes. Thus even this loose bound is below 32,767.
The full-window fixture also exercises maximal escaping, multibyte titles,
64-bit counters and art/context/now; it measured **13,616 JSON bytes** for quote/backslash titles (11,016 for
three-byte UTF-8, 11,056 for four-byte UTF-8) and must remain below 16,384
bytes. Artwork
GET is separate (3,072 raw / 4,096 base64 bytes), not embedded in STATUS.
The C tokenizer holds 640 bounded tokens; arrays never exceed `CAT_PAGE_MAX`.

Provider HTTP bodies remain limited to 64 KiB, except categorized Search
(512 KiB, including ignored presentation fields), the bounded ARTIST_V4 envelope
(256 KiB), and the v8.5 metadata batches below; context roots to 64 pages and
256 inline tracks; URLs/cursors to 2,048 bytes. Search/Liked retains eight
cursor checkpoints, library browser at most 64 per frame (v8.2 stack: at most five parents). Queue retains 32 previous
occurrences, current, and one 20-track window (53 total); staged metadata cache
at most 73 distinct identities. No whole-library shuffle or collection scan is
allocated. Previous beyond the cursor ring replays a mutable root and may
report a changed catalog. A window has a 30-second total deadline and at most
64 provider operations; replay retains the last eight checkpoints before its
target so nearby Previous presses reuse them. These bounds do not claim a total RSS measurement.

## Requests and replies

Every request contains `v` and `command`; no duplicate, unknown, or null fields
are permitted. Unsigned integers must fit their declared widths. The common
mutation/STATUS reply is `{v,ok,accepted,error,state}`. `ok` is admission/read
success; `accepted` says work was queued/applied, not that remote effects,
playback, or audible output completed. `error` is null on success. Poll STATUS
and queue_status for completion. Refusal does not acknowledge a mutation.

Public reads (no other parameters): `status`, `info`, `completion`,
`queue_status`. Catalog requests:

- `search{query,offset?}` or `saved_tracks{offset?}` starts at offset 0, without
  instance/generation. `query` is required only for search, nonblank, <=96 bytes.
- Continuing either root requires `instance_id,generation,offset` and the same
  query (search only). Generation is the current **catalog** generation. Only
  adjacent +/-20 offsets are admitted; forward requires `has_more`. Each
  accepted navigation immediately advances the catalog generation, invalidates
  the old window and publishes one complete new window on success. No
  `pagination_unqualified` shortcut is used. Opaque provider links stay private.
- `library_playlists`, `library_albums`, `library_next`, `library_previous`,
  `library_back` require `instance_id,generation` (catalog generation).
  `library_open` additionally requires `index` (0..19 within current entries).
  Last good library rows remain visible during loading and recoverable errors.
- `select{generation,index}` binds the current catalog row, as in v7; no URI is
  accepted from a client. Index must be within the current actual row count.
- `track_durations{instance_id,generation,offset}` returns
  `track_durations:{schema_version:1,generation,offset,rows:[{index,duration_ms}]}`;
  duration null means unknown. `catalog_geometry` with those parameters returns
  `{schema_version:1,generation,offset,eligible_inline_tracks,root_page_count,
  last_page_next_link,unresolved_page_hydration}`. These read-only diagnostics
  still accept offsets on the legacy five-row grid, but require exact state
  equality. `library_probe{instance_id,generation}` remains diagnostic/opt-in.

Playback/control requests:

- `pause`, `resume`, `stop`, `next`, `previous` require
  `instance_id,generation` where generation is **playback** generation.
- `save{instance_id,generation,saved:bool}` writes the current queue playback
  URI captured at admission; it never accepts a URI or browser index. One write
  followed by one contains readback, at most ten seconds total; no automatic
  retry. HTTP 401/403 => `queue.error:"save_forbidden"`; transport, timeout or
  malformed response => `save_unavailable`; mismatching readback =>
  `save_unconfirmed`. `saved` becomes unknown on admission/failure. A late result
  cannot update a different playback generation. Remote writes are not rolled
  back if cancellation occurs after Spotify has applied them. Playback/auth and
  browser state survive collection failures. Contains/write success in fixtures
  is not a live account permission witness.
- `shuffle{instance_id,generation,on:bool}` reorders only the unplayed tail of
  the retained context window. Each subsequent provider window is similarly
  shuffled using a fixed SplitMix64 occurrence rank seeded by queue epoch.
  Duplicate URIs remain distinct occurrences. Current/history never move;
  turning shuffle off restores provider order of the remaining cached tail.
  This is deterministic bounded-window shuffle, not a uniform permutation of
  an arbitrarily large entire context. Next skips; Previous retraces actual
  occurrence history, regardless of shuffle changes.
- `repeat{instance_id,generation,mode:"off"|"context"|"track"}`.
  Track repeat reserves the same occurrence only on a positively qualified
  natural end; explicit Next still skips, Previous still retraces history.
  Context repeat wraps finite playlist/album/Liked provider cursors to their
  beginning, retaining Previous across wrap. Mutable provider content may have
  changed. Radio has no finite context: context mode is refused there. With
  repeat off the preexisting playlist/album-to-radio behavior is retained.

New controls refuse stale identities, failure, load/control pending, a pending
queue ticket, and concurrent actor work. Queue epoch increases on selection,
not on toggles. Generation always changes on actual new Player load, including
repeat. Natural progression still requires decoder exhaustion, terminal,
sink-stop and helper-stop acknowledgements, positive admitted samples and no
failure; it is consumed once. Stop disarms progression. No fabricated end,
stop, seek, admission, or acoustic witness is introduced.

Enrollment remains `authorize{instance_id}`, `pairing` / `cancel_authorization`
with `instance_id,authorization_id` (>0), and `logout{instance_id,generation}`
(playback generation). Pairing replies carry `{instance_id,authorization_id,
verification_uri,user_code,remaining_ms}` in `pairing`; the code is never in
STATUS. No enrollment scopes change.

Artwork remains `art_get{instance_id,generation,art_epoch,image_id,size,offset,
request_id}` or `art_cancel{instance_id,generation,art_epoch,request_id}`. Sizes
64/300; chunk offset multiple 3,072; request_id 0 only for a new transfer at 0.
Art GET replies in `art`: `{state:"pending",request_id}`,
`{state:"unavailable"}`, or `{state:"ready",request_id,image_id,size,total_bytes,
offset,data_b64,eof}`. Caps remain 32,768 / 98,304 bytes. The native cache holds at most 384 KiB
of encoded payloads and 128 entries, evicting the least recently used first.
These handles retain instance/catalog/art-epoch fencing and now playback binding.

## STATUS fields

`state` has `phase` (fixed actor state), `busy`, `generation` (catalog u64),
`query`, `offset` (u32), `tracks:[{uri,title,artist}]`, `has_more`, `error` (null
or fixed code), `load_queued`, `grant_present`, `authorization`,
`paging_qualified`, `native_next_link_body_validated`, `playback`, optional
`library`, optional `art`. Track URIs are canonical 36-byte Spotify track URIs.
`native_next_link_body_validated` is request-local evidence only, reset on each
navigation; it may represent lookahead rather than provenance of displayed rows.

`authorization` is `{id,phase,phone_url,remaining_ms,cancelable,step:"playback"}`.
ID zero means no active attempt. phone_url is empty except a cancelable pairing
prompt; remaining_ms <=240,000 there. Authorization phases: idle,
requesting_code, awaiting_user, authenticating, saving, complete, canceled,
expired, denied, error, save_unconfirmed. State phases also include searching,
library_loading, loading, signing_out, ready, load_queued, signed_out, signed_in,
restoring, recovering, playback_complete. Canceled/expired/denied are terminal
prompt states, not successful authorization.

`library:{view,title,entries:[{title,artist,kind}],can_previous,can_back,scanning}`.
Views playlists/albums carry entries, no tracks; views playlist/album carry
tracks, no entries. kind is playlist/album. Empty scanning pages require more.

`art:{epoch,rows:[{index,image_id,small,default}],context,now}`. Context/now null
or `{image_id,small,default}`; now additionally has `playback_generation`.
Indexes are strictly increasing and refer to the actual visible rows. IDs are
32 lowercase hex characters; at least one supported size must be present.

`playback:{phase,generation,pcm_samples,pcm_nonzero,sink_running,failed,
control_pending,join_complete,load_pending,position_ms,duration_ms}`.
Playback generation and counters are u64; counters count interleaved S16 samples
(two per frame), `pcm_nonzero<=pcm_samples`. duration_ms is null or 1..86,400,000
from identity-checked current-track metadata; resets on each generation. Phases
idle/loading/playing/paused/stopped/ended/failed/closed keep v7 meaning.

**Position method and error:**
`position_ms = min(known_duration, floor(max(pcm_samples/2 - 14464,0)*1000/44100))`.
The fixed subtraction includes the helper's <352-frame packetizer carry and
nominal 14,112-frame PCM ring (7,056 frames x2, 320 ms). DATA samples are counted
only after the exact helper ACK; unsent decoder packets and synthetic EOF
silence never enter the counter. Playback owns this calculation, not the UI.
It freezes when paused (no acknowledged PCM), resumes on admitted PCM, and
resets with the PCM epoch. It does not interpolate from poll time. Pause/Stop
teardown may discard buffered audio; resuming may therefore skip that tail.

Under a running, lossless receiver with only those buffers, buffer occupancy
uncertainty is at most 328 ms; ACK/update granularity adds up to one decoder
packet (4096 frames, 93 ms), plus actual ACK transit/poll latency. This is a
**conditional nominal error budget**, not an acoustic guarantee. Helper ACK
proves local DATA acceptance/UDP submission, not receiver consumption. The
stock receiver exposes no DAC-consumed counter through DSCP, RAOP queue depth
or underrun signal here. Stalls, dropped UDP, extra receiver queues and physical
DAC latency have **no proven finite end-to-end error bound**. Do not present
position:1 as sample-accurate seek/synchronization or hardware qualification.
The 7056x2 configuration is also encoded in the imported EOF sink's 160 ms
period comment; historical local receiver research observes that profile.
No physical device was used to implement/validate this estimator.

`queue_status` replies `{v,ok,accepted:false,error,queue}`. queue has
`schema:1,enabled,instance_id,epoch,kind,generation,pending,auto_enabled,can_next,
can_previous,error,current,saved,shuffle,repeat`. kind none/playlist/album/liked/
radio; generation is playback generation. current null or
`{title,artist,duration_ms}`; it never follows browser navigation. saved is
bool when known (pre-load contains snapshot or confirmed write), null otherwise;
it is not a continuous remote subscription. Contains is attempted before each
load with a five-second bound; failure leaves null and does not block playback
beyond that bound. No write qualification is inferred from this read. shuffle bool; repeat string enum.
An empty queue has zero epoch/generation, null current/saved, false flags, off
repeat. `can_*` reflects admission health. Queue errors additionally include
queue_unavailable, radio_unavailable, playback_failed, queue_limit and the three
save errors above.

`completion` remains `{generation,reason,terminal_observed,
decoder_integrity_verified:false,sink_stop_ack,helper_stop_ack,failed,pcm_samples,
pcm_nonzero}`. Reasons none/decoder_exhausted/read_failure/decode_failure/
sample_failure/explicit_skip/sink_failure/sink_stop_failure/no_pcm_output.
Never interpret this schema as a decoder-integrity or speaker-output certificate.

## Error codes and client integration

Common refusals: invalid_request (parse/duplicates/unknown/null),
unsupported_version, invalid_parameters, invalid_page, stale_instance,
stale_catalog, stale_selection, stale_playback, busy, operation_limit,
setup_required, recovery_required, playback_unqualified, playback_busy,
playback_failed, playback_state, catalog_terminal, queue_disabled,
queue_unavailable. Enrollment: stale_authorization, pairing_unavailable,
authorization_not_cancelable; asynchronous authorization_failed, vault_failed,
vault_unconfirmed. Catalog: operation_failed; library_unavailable,
library_changed, library_limit (last good library window kept). Diagnostic:
probe_disabled, catalog_geometry_unavailable, track_durations_unavailable,
completion_unavailable. Artwork: stale_art, art_unavailable, art_limit (plus
common stale_instance/catalog, busy, invalid_request). Remote URLs, provider
errors, tokens and account names are not exposed as public errors.

No C signature was changed. New builders: `cat_begin_save(...,bool saved,now)`,
`cat_begin_shuffle(...,bool on,now)`, `cat_begin_repeat(...,cat_repeat mode,now)`;
all take path, instance and playback generation. New command enum values are
appended. UI owners must replace five-row strides/limits with `page_size` (and
CAT_PAGE_MAX for storage), use `playback.has_position/position_ms` and
`has_duration/duration_ms`, and render queue `has_saved/saved`, `shuffle`,
`repeat` only after the corresponding INFO capability. Existing cat_begin,
cat_begin_library/playback/queue/art signatures are unchanged.

## Collection authentication evidence

Native enrollment requests `streaming user-read-private`, unchanged. Collection
uses the existing Login5 stored-credential access token plus spclient client
token, collection protobuf media type and set `collection`. It requests no
Web API `user-library-read` / `user-library-modify` scopes. Endpoint/schema
reference: [go-librespot library_write.go](https://github.com/devgianlu/go-librespot/blob/master/spclient/library_write.go).
The vendored `collection2v2.proto` already defines WriteRequest; v8 adds the
matching Contains messages. Offline HTTP fixtures exercise actual Login5/token
and endpoint/media/body behavior, add/remove, refusal and mismatching readback.

The alternative librespot TokenProvider calls
`hm://keymaster/token/authenticated?scope=...&client_id=...&device_id=...` and
checks returned scopes. It is a different Mercury path, not an extension of the
device-code token or Login5 grant. Its source explicitly warns not all
scope/client-ID combinations work; upstream
[403 reports](https://github.com/librespot-org/librespot/issues/1532) include this
native client ID and library scopes. No keymaster fallback is attempted. Keymaster scope minting has not been tested live by this implementation.
The coordinator supplied a 2026-10-16 live collection write/readback witness for
this client; v8.2 therefore advertises save from sign-in, with explicit session
withdrawal on refusal. That supplied witness is separate from these fixtures.

## Offline validation (2026-10-16)

`scripts/test-native.sh` (cached locked dependencies, `DISC_SKIP_FETCH=1`):
158 service tests and 3 trust tests passed; helper self-check 2,489 checks,
Python volume test and 4 control tests passed. The service fixtures include
native HTTP Search continuation, Liked root restart, actual Login5 collection
write/readback success/refusal, generation refusals, deterministic queue
behavior, UTF-8/escaping limits and pause/reset position accounting.
`make -C ui/tests/spotify parser OUT=$PWD/build/t`: 208 checks passed.
`scripts/build-native.sh` also succeeds for the static MIPS target. These are
host/source/build results; Spotify account permissions, receiver timing, RSS
and acoustic playback remain for coordinator hardware acceptance.

Final static, stripped MIPS32r2 artifact: `build/native/disc-resident-service`,
11,881,412 bytes; SHA-256
`717b286e1cf0794754a227d4c60caa0e9ab578480c2979577bbee9690f389335`.

## v8.1 additive unavailable-track handling (N-11)

`queue_status.queue.skipped` is a u32 count of unavailable queue occurrences
skipped since the last admitted user mutation (including catalog navigation,
selection, playback controls, save and settings). Reads and refused mutations
do not reset it. It saturates at `4294967295`; successful natural progression
keeps it. An empty/reset queue reports zero. The C parser accepts older replies
without this field as zero. `queue.error:"track_unavailable"` means progression
gave up, with automatic progression disarmed and no playback failure invented.
A successful skip leaves `error:null`; a client can compare `skipped` for a toast.

Natural progression, Next and Previous skip only a preflight-classified
unavailable item, in the requested direction, including the first item returned
by a new provider window or context-repeat restart. After **five consecutive
unavailable items**, or reaching the end of the retained direction sooner, the
queue stops with `track_unavailable`. A playable item resets the consecutive
budget, not the public count. Repeat-track failure advances instead of retrying
the same occurrence. Explicit `select`, including selecting row zero to start
a context, still fails visibly; it never silently selects another queue row.
There is no separate context-play command in v8.

Only successful loads advance playback generation. The bounded skip transaction
retains its original epoch/ticket fence until commit. Stop/Logout cancel and
disarm it. Unavailable occurrences are removed from the staged window/history; they never
become played history. A skipped item cannot create samples, a terminal, sink/helper ACKs,
or completion evidence; natural progression still needs every preexisting
completion predicate, consumed once. Transport, authentication, protocol,
identity, decoder and sink failures are not classified as skippable. A decoder
failure after a key was accepted remains a real playback failure.

Before returning unavailable, the native preflight tries each distinct
metadata-listed Ogg Vorbis file in **320, 160, 96 kbit/s** order as of v8.9. It then tries
up to **three distinct direct alternative track IDs** from Spotify's original
metadata `alternative` field, in provider order, each with the same three Ogg
choices. There is no recursive traversal or guessed ID/file. Each source must
pass its own identity, availability, country/catalogue, embargo and explicit
content checks. At most **four metadata identities and twelve key requests**
are examined, under one cancellable **30-second** preparation deadline. The AP
key request itself has its existing 1.5-second response timeout. Timeouts and
other transport/protocol errors abort without declaring the track unavailable.
AAC/MP3/FLAC and other formats are never tried by this native fallback.

A successful preflight hands the exact file, format, metadata and accepted key
to the Player's existing cancellable loader; it cannot reselect the first file
or repeat the AP key request. For a provider-declared alternative, the Player
controller binds the **actual source** URI and metadata; the queue keeps the
**requested occurrence** and its display/collection identity. Source metadata is
not relabeled as the original track, and playback generation still comes only
from an actual enqueued Player load. The chosen file is pinned as the sole file
for TrackChanged validation. Existing decoder request binding and completion
qualification remain in force.

The provided device observation was `AesKeyError` (`0x0e`), sequence-matched by
`core/src/audio_key.rs`, with the two-byte big-endian refusal code `1` (core
Unavailable kind 14). The request contains a 20-byte file ID, 16-byte track ID,
sequence and two zero bytes. This establishes that Spotify's access point
refused the **track/file key request**; this codebase provides no authoritative
meaning for refusal code 1. It does not establish a licensing, market, account
or entitlement cause. No live metadata or alternative-key results for Liked
#22 were collected during implementation, and no physical device was accessed.

Fixed-field `disc_audio_alternative_v1` diagnostics record candidate identity
ordinal (0 = original; 1..3 = provider-declared alternative), Ogg bitrate and
`key_accepted`, `key_refused`, `key_error`, `metadata_restricted` or
`no_supported_file`. Existing `qualification_audio_key_diagnostic` records the
actual refusal code for each rejected key. Neither diagnostic includes private
URIs, file IDs, keys, tokens or titles. These logs let hardware qualification
report which legitimate alternatives Spotify actually offered and accepted.
Normal terminal DecoderExhausted (code 1) and ExplicitSkip (code 5) diagnostics
use `disc_playback_end_v1`; genuine failures retain `disc_playback_failure_v1`.

N-11 offline validation: `DISC_SKIP_FETCH=1 scripts/test-native.sh` passed
170 service tests, 3 trust tests, 2,489 helper checks, the Python volume check
and 4 control tests. Vendored playback library: 12 tests passed (select the
service package alongside playback to inherit vendored OpenSSL).
`make -C ui/tests/spotify parser OUT=$PWD/build/t`: 219 checks passed.
`DISC_SKIP_FETCH=1 scripts/build-native.sh`: static stripped MIPS32r2 build
passed; `build/native/disc-resident-service` is 11,881,416 bytes, SHA-256
`497f25ed632e1e6ab3101464913600043fdb8f3d0d4a871d0175e5b6dd321223`.
These are offline source/build fixtures, not live Spotify or hardware acceptance.


## v8.2 discovery and save advertisement (N-12 / #30, N-6 / #15, N-9 / #18)

This section supersedes the original process-local save qualification rule.
INFO advertises integer `search_categories:1` and `recent:1`. It advertises
`save:1` immediately when `grant_present` and queue enabled, except while
signing out or after `save_forbidden` in this authenticated session. A queue
reset, navigation, new playback, or a subsequent transient collection failure
cannot restore a forbidden session. Save requests then refuse `save_forbidden`
without another remote write. Logout/new sign-in resets the refusal. Transient
`save_unavailable` / `save_unconfirmed` retain the capability and existing
unknown-saved/error semantics. UI: hide save after forbidden; toast transient
failures; refresh INFO after sign-in and collection results. A capability is
availability, never evidence that a particular write completed.

Example signed-in INFO capabilities (queue enabled, art disabled):

```json
{"page":20,"position":1,"queue":1,"shuffle":1,"repeat":1,"save":1,"search_categories":1,"recent":1}
```

### Categorized search and artist pages

Legacy `search` remains the track-only paged search. An updated UI uses the
new fenced root command instead:

```json
{"v":8,"command":"search_categories","instance_id":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","generation":12,"query":"Doors"}
```

`generation` is the **current catalog generation**, including zero at startup;
query follows the existing nonblank / no-control / 96-byte rules. No offset,
index, playback generation, URI, or provider cursor is accepted. Admission
advances catalog generation exactly once, keeps the last good window while
loading/error, and uses existing library job instance/generation result fences.
All replies use the normal state envelope. Successful root state contains:

```json
{"library":{"view":"search","title":"Doors","entries":[{"title":"Top tracks","artist":"","kind":"tracks"},{"title":"Artists","artist":"","kind":"artists"},{"title":"Albums","artist":"","kind":"albums"},{"title":"Playlists","artist":"","kind":"playlists"}],"can_previous":false,"can_back":false,"scanning":false},"tracks":[],"offset":0,"has_more":false}
```

This chooses **separate category windows**, opened by existing `library_open`
with the latest instance/catalog generation and entry index. Search stores the
first **20 hits per category**, at most 80 entities, from one bounded search
response. Empty categories remain openable empty views. This is a top-results
snapshot; provider `total` does not promise additional category pages. A new
search refreshes the snapshot. `tracks` views expose `state.tracks` for existing
`select`; `artists` / `albums` / `playlists` views expose entries with singular
kind artist / album / playlist. Opening album/playlist uses the existing
track-context browser and queue provider, including Play (select row), Shuffle,
Next/Previous and context-repeat semantics. Search/artist top-track selection
and recent-track selection seed radio like legacy Search.

An artist entry opens `view:"artist"` with two ordered entries:
`{"title":"Top tracks","artist":"","kind":"tracks"}` and
`{"title":"Albums","artist":"","kind":"albums"}`. Opening Top tracks
exposes selectable hydrated tracks; Albums exposes openable albums (album,
single and compilation groups, deduplicated by album identity). Artist tracks
use the current country group, or an explicitly unscoped/worldwide group;
another country's group is never substituted. Artist tracks and albums each
retain the first 256 entities (deduplicated albums), truncating larger
discographies, with 20-row `library_next` / `library_previous`
windows. Album expansion is the existing 256-track bounded metadata path.
Artist metadata envelope type, extension kind, status, URI and GID all must
match before publication. Track hydration retains existing identity checks.

The view stack retains at most **five parents**; no arbitrary client URI can
extend it. `library_back` restores the exact cached parent window, offset and
next/previous state without a provider request, while advancing the public
catalog generation. For example:
Search → Artists → Artist → Albums → Album → Back returns to Albums, then
Artist, Artists, Search. Navigation and failures leave playback ownership alone.
All windows remain <=20 entries OR tracks (never both), and art rows index the
same visible collection; existing art epoch/generation fencing remains intact.
Names and serialized reply/tokenizer limits are unchanged. Category labels have
no artificial artwork; missing provider art stays absent.

Endpoints: search is `POST https://api-partner.spotify.com/pathfinder/v2/query`,
GraphQL `searchDesktop` persisted query (`limit=20`), with the session's Login5
bearer and client-token. A fresh session tries the four known query hashes
newest first. After a valid result, the browser remembers just the successful
slot and starts the next search there. HTTP 400/404/412 or a
`PersistedQueryNotFound` error clears that preference and tries the remaining
hashes newest first, each at most once. Any other failure ends the search.
Results come from `data.searchV2.{tracksV2,artists,
albumsV2,playlists}.items` (tracks one level deeper at `item.data`); restricted,
unavailable or malformed hits and null sections are skipped. The earlier spclient
`/searchview/km/v4/search` answered HTTP 400 live on 2026-10-17 and was removed.
Artist/album/track metadata: POST `/extended-metadata/v0/extended-metadata` with
ARTIST_V4 / ALBUM_V4 / TRACK_V4; GET existing `/playlist/v2/playlist/{id}` for
playlist contexts. Existing legacy Search still uses
`/context-resolve/v1/spotify:search:{query}`. No Web API development client ID
or new scope is introduced. Persisted-query hashes rotate (Spotify ships new web
bundles); a release must refresh the list when all four stop answering.
These sources/fixtures do not qualify current Spotify deployment compatibility.

### Recently played on this DISC

```json
{"v":8,"command":"library_recent","instance_id":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","generation":20}
```

This fenced library root returns `view:"recent"`, title
`"Recently played on this DISC"`, and entries such as
`{"title":"Track","artist":"Artist","kind":"track"}`. Opening an entry
returns `view:"track"`, one hydrated selectable track, and Back returns to the
same recent snapshot. Existing next/previous library paging exposes at most
20 of the retained 32 entries per window. An empty session returns an empty,
terminal recent root. It makes no Spotify history request.

**Scope: only this DISC, this signed-in service session.** Native retains a
32-distinct-track RAM MRU (most recently started first), recorded only after
successful playback load with playing/sink/sample qualification, for explicit
selection and queue progression. Admission, browsing, failed loads and skipped
unavailable items do not enter history. Repeat/replay moves the track to front;
there are no timestamps or listening-duration claims. The MRU is private,
never serialized into the vault or logs, and clears on logout/process exit.
It is not Spotify-wide recently played. An open recent view is a bounded
snapshot; reopen the root to refresh it.

### C API handoff

No existing signatures or command enum numbers change. Additions:

- `cat_client.search_categories_capable`, `recent_capable` (INFO integer v1).
- Appended `CAT_SEARCH_CATEGORIES`, `CAT_LIBRARY_RECENT`.
- `cat_begin_search_categories(client,path,instance,catalog_generation,query,now)`.
- `cat_begin_library(...,CAT_LIBRARY_RECENT,instance,catalog_generation,0,now)`.
- `cat_library_is_container(&state.library)` handles playlists, albums, search,
  artists, artist and recent. Use it instead of comparing just playlists/albums.
  `tracks` and `track` are selectable track views; existing playlist/album stay so.
- `cat_entry.kind` storage grows from 9 to 10 bytes for `"playlists"` plus NUL.
- Existing `cat_library.view`, entries[].kind, counts, art, Back and paging
  fields cover every new shape; no mixed-row index mapping is needed.

The UI owner must wire categorized search and the Home recent root only after
INFO advertises them, render/open category/artist/track entry kinds, use catalog
fences for library navigation and playback fences for queue controls, and keep
Back available in nested views. UI-owned source and device are untouched here.

### v8.2 offline validation (2026-10-16)

`DISC_SKIP_FETCH=1 scripts/test-native.sh` passed: 183 service tests, 3 trust
tests, 2,493 helper self-checks, the Python volume source check, 4 control tests
and 17 DACP tests. New fixtures cover categorized search and artist metadata
HTTP/auth/media/identity paths, search refusal, album/playlist queue snapshots,
recent paging/open/back, nested Back without HTTP, catalog fences, session save
withdrawal, history privacy/deduplication/limits and malformed provider limits.
Existing maximal escaping/UTF-8/full-20-row serialization fixtures remain green
below 16,384 JSON bytes (32,767-byte socket ceiling).

`make -C ui/tests/spotify parser OUT=$PWD/build/t` passed **240 checks**,
including legacy capability defaults, new integer capabilities, every new view,
all four category entry kinds, container/track separation and request fences.
`git diff --check` passed. UI-owned source and helper/firmware source were not changed. No device was
accessed by this implementation.

`DISC_SKIP_FETCH=1 scripts/build-native.sh` passed. Final
`build/native/disc-resident-service`: static, stripped ELF MIPS32r2,
**11,946,976 bytes**, SHA-256
`4d1694c94c7f15364db156d9419c3c4779b8757ec73facec98cbd57234c7aa05`.
These are fixture/build results only; new Spotify routes are not live-qualified.


## v8.3: current lyrics and in-stream seek

INFO adds integer `lyrics:1` and `seek:1`. Both requests require `v:8`, the
pinned instance and a nonzero **playback** generation. Catalog navigation never
changes this binding. No URI, browser index, URL or account field is accepted.
These are implemented protocol capabilities; fixture qualification is not a
live-account availability or stock receiver/acoustic qualification.

### Lyrics (N-5)

Exact request (repeat it to poll loading; offsets are line indexes, 0..512):

```json
{"v":8,"command":"lyrics","instance_id":"0123456789abcdef0123456789abcdef","generation":7,"offset":0}
```

Exact available reply, with a synthetic lyric line:

```json
{"v":8,"ok":true,"accepted":false,"error":null,"lyrics":{"instance_id":"0123456789abcdef0123456789abcdef","generation":7,"state":"available","sync":"line","offset":0,"total":1,"has_more":false,"lines":[{"start_ms":1000,"text":"Synthetic fixture line"}],"provider":"Musixmatch","colors":{"background":1122867,"text":16777215,"highlight":16776960},"rtl":false}}
```

Exact loading reply:

```json
{"v":8,"ok":true,"accepted":false,"error":null,"lyrics":{"instance_id":"0123456789abcdef0123456789abcdef","generation":7,"state":"loading","sync":"none","offset":0,"total":0,"has_more":false,"lines":[],"provider":"","colors":null,"rtl":false}}
```

`unavailable`, `forbidden`, and `error` have the identical empty shape with that
`state` string. A stale/refused request instead returns, for example:

```json
{"v":8,"ok":false,"accepted":false,"error":"stale_playback","lyrics":null}
```

`sync:"none"` available lyrics use `start_ms:null` on every line. Preserve empty
separators. `rtl` reflects Spotify's flag; the UI must provide appropriate text
layout/fonts. Highlight line groups against STATUS's playback position, never
a fetch-completion timer. **Display `provider` alongside the lyrics whenever
nonempty**: `providerDisplayName` is preferred, otherwise `provider` is used.
Attribution is retained in full (over 200 UTF-8 bytes is an error). Colors are
optional 24-bit RGB integers, converted from Spotify's signed ARGB fields.

One explicit fetch per retained current track uses native Login5 + client-token,
validated Spotify HTTPS spclient base and `/color-lyrics/v2/track/{base62}`.
There is no separate login, cookie, scraping/fallback service, retry, or disk
cache. Resolver, token acquisition, request and bounded body collection share
one 10-second deadline. HTTP 204/404 or valid empty text => `unavailable`;
401/403 => `forbidden`; timeout, 429, other statuses, malformed schema, invalid
line timings or exceeded limits => `error`. Terminal results are cached, so
polling or changing offsets never retries. Only the current track is cached;
changing tracks/session aborts the one outstanding task and drops its data.
The next-track cache/prefetch is intentionally omitted. Read admission requires
healthy playing/paused playback and refuses load/queued-control pending states.

Bounds: HTTP body <=65,536 bytes, <=512 lines in RAM, <=40 lines per reply,
each line <=200 UTF-8 bytes after control characters are normalized to spaces
and truncation at a code-point boundary. NUL is refused. Provider controls are
refused. Unsynced timing is never invented; line-synced starts must be decimal,
nondecreasing, and <=86,400,000ms. Quotes/backslashes expand at most 2x in JSON;
`40*(400+64)+400+1024 = 19,984` bytes is a conservative reply ceiling, below
32,767. Worst-escaping and multibyte fixtures verify the bound. A window beyond
`total` is empty with `has_more:false`. A 513-line or >64KiB response is `error`,
never silently reported as unavailable.

C additions: `CAT_LYRICS`, `CAT_SEEK`, `client.lyrics_capable`, and
`client.lyrics` (`cat_lyrics`, `CAT_LYRICS_LINES=40`, `CAT_LYRICS_TEXT=200`).
`cat_lyrics` contains phase, generation/instance, offset/total/count/has_more,
synced/rtl, provider, optional RGB colors and lines with `has_start/start_ms/text`.
Use `cat_begin_lyrics(client,path,instance,playback_generation,offset,now)`;
advance by the returned count while `has_more`. `cat_step` uses the existing
nonblocking transport. Each reply is checked against the requested generation,
instance and offset. Accepted STATUS clears cached C lyrics on sign-out or a
new playback generation. The UI must also discard a displayed view when its
playback generation changes.

### Seek and scrubbing

Exact request:

```json
{"v":8,"command":"seek","instance_id":"0123456789abcdef0123456789abcdef","generation":7,"position_ms":45000}
```

It uses the existing `{v:8,ok,accepted,error,state}` mutation reply. `ok:true,
accepted:true` means admitted; poll STATUS for completion. `state.busy` stays
true during scrubbing; playback `control_pending` is true while waiting for the
native Seeked acknowledgement. Stale identity, idle/stopped/ended/failed,
unknown duration, load pending, queue transition or other actor work is refused.
`position_ms` is u32 and clamped to `[0,duration_ms-1]`; negative/null/overflow
values are refused. `cat_begin_seek(client,path,instance,playback_generation,
position_ms,now)` builds the request and requires advertised `seek:1`.

Mechanism: **in-stream decoder seek**, retaining playback generation, queue
occurrence, saved/shuffle/repeat state and lyrics binding. Reload was rejected
because it would unnecessarily replace all those identities and introduce a
paused-load transition. Native PCM admission is interrupted before enqueuing
seek. The decoder serializes seek after any in-flight PCM exchange; HelperSink
sends DSCP FLUSH, helper drops packetizer carry, sends RTSP FLUSH with next
sequence/timestamp RTP-Info and awaits its exact ACK before new PCM. Only then
does the sink restart its pacer. The decoder emits the same-request Seeked
callback with its actual packet-aligned position. While paused, Pause already
closed/acknowledged the helper stream; seeking stays paused and emits no PCM.
Resume starts a fresh stream at the new decoder position.

A single 30ms-debounced pending slot coalesces bursts; the latest target wins.
Requests arriving during the current seek replace that slot rather than
creating additional workers or an unbounded command queue. Stop and Logout can
interrupt an active seek; other load/control pending requests remain refused.
The resident watchdog allows up to 55 seconds while source bytes are being
consumed, with a five-second no-progress limit sampled every 100ms. Expiry or
caller cancellation cancels source I/O and waits up to five seconds for a real
Stop acknowledgement. Confirmed Stop clears seek pending state and disarms
progression, retaining a usable player for subsequent selection. It does not
invent a successful rebase or natural end. Failed Stop/cleanup, genuine decoder
errors and sink failures still fail closed. This corrects the former fixed
ten-second acknowledgement failure without changing the wire schema.
The helper's old 16-FLUSH qualification cap is replaced by checked u64 counters.
No DACP paths change. The stock receiver source research supports the FLUSH
control path but does not establish audible buffer clearing on hardware;
coordinator hardware testing remains required.

Position accounting retains cumulative PCM/completion counters. After FLUSH,
record the admitted-sample baseline before new PCM; on the fenced Seeked
callback set the base to the actual decoder position. STATUS reports:
`base_ms + max(0,(samples-baseline)/2 - (352+7056*2))*1000/44100`, clamped to
duration. This retains v8's nominal downstream compensation. Paused position
freezes. It is not a measured DAC clock. Acknowledged seeks invalidate old
completion/structural snapshots. No seek is represented as a new track load.

Natural completion after an explicit acknowledged seek still requires genuine
decoder exhaustion, the current request/proof epoch, positive admitted PCM,
legal EOS, drained actual decoder packet queue, full declared-source span and
EOF proof, plus matching sink/helper STOP ACKs. The strict reader accounts for
every page from BOS. On the same immutable native stream it can continue from
the live parser or a previously verified page boundary (see v8.10). Otherwise
it replays from BOS. All paths validate pages without decoding skipped packets.
Replay retains the strict source limits (32 MiB, 8192 pages, 1,000,000 acquired
packets) and a 60-second cooperative decoder guard, including initial restore.
Resident in-stream seeks apply the earlier watchdog described above.
Cancellation wakes streaming-source condition-variable waits and is checked
between cached/source reads; it cannot preempt a filesystem syscall or an
individual decoder CPU operation. Nonzero seeks keep `prefix_verified:false`
and `complete_for():false`. The separate suffix-exhaustion predicate requires
the real Seeked acknowledgement. It never claims continuous-prefix decoding
or codec integrity.
Initial nonzero loads and failed/unacknowledged seeks do not gain this predicate.
Queue completion is still consumed once per playback generation.

Validation is synthetic/host-only: JSON fixtures (synced, unsynced, RTL,
malformed, limits and HTTP status classification), C request/parser fixtures,
real strict encoded Ogg decoding through a synthetic DSCP peer, forward/backward
seek, paused seek/resume, near-end natural exhaustion, pending/stale admission,
coalescing and rebase arithmetic. Live lyrics rights/availability and audible
stock receiver FLUSH behavior have not been tested here. No device was touched.

## v8.4 Wi-Fi playback recovery

When the queue is enabled, INFO adds `capabilities.wifi_resume:1`. STATUS may include the optional boolean
`state.reconnecting` (absence means false). It is true while native retains a
playback resume intent across an invalid AP session and while loading its
replacement. Existing playback phases and output ownership flags retain their
meaning; the flag does not certify a running sink or a completed join. Updated
clients show “Reconnecting…” on Now Playing and the mini-player, within the
existing circular 360×360 layout. Strict older parsers need this additive field
and capability added, as with the earlier v8.x extensions. Older UI builds reject
INFO containing the unknown `wifi_resume` capability: native and UI must ship together.

Only settled playing or paused playback with a known private queue/current track
is eligible. Native retains its bounded queue window, provider context, settings
and last nominal audible position in RAM, never on disk. The old Player and its
loaders must positively join before a new session/Player is installed. A new
instance id and catalog generation invalidate old requests. The replacement
Player starts after the retained playback generation, and its real Load creates
a new generation; the queue rebinds only after matching playback confirmation.
Paused recovery loads paused without starting the sink. A failed Player's last
active snapshot is eligible only within five seconds of its first observed failure;
an admitted Select or queued load excludes it. STATUS updates position without
cloning an unchanged queue snapshot.

A resume gets at most three restore-load attempts, counted only after successful
authentication and immediately before restore work. Retryable network authentication
failures (client token/AP/Login5 connection failures, including DNS/no route;
existing classified kinds 4/14) do not consume this budget. The saved intent and
`reconnecting:true` survive those failures with the unchanged session retry/backoff
policy (starting at 1 s, doubling to 30 s). Successful authentication resets
the next restore retry delay to 1 s; session loss during a restore refunds that
load attempt and retains the original wall deadline. Each authentication and load retains
its existing deadline. The whole resume is bounded to ten minutes of monotonic
wall time from the first observed invalidation, across authentication, backoff,
epoch changes and restore loads. Ten minutes allows a temporary router/AP restart
while retaining the track and position. If more than two minutes have elapsed
from that invalidation (or the last explicit Play during reconnecting, whichever
is later) when the replacement is ready to play, it restores PAUSED
through the existing paused-load path: the user presses Play. At exactly two
minutes or less, a playing intent resumes automatically. A paused intent stays
paused. The ten-minute deadline still bounds authentication and paused restore. Exhaustion or expiry surfaces
`playback_failed`, clears `reconnecting`, and disarms automatic resume. The existing
250 ms epoch monitor enforces expiry even while authentication/backoff is pending;
restore admission and publication also check the deadline. Once unpause has
been sent, expiry no longer cancels that restore while playback confirmation is
pending; every restore error and new attempt clears that exemption. A retry after
a failed unpause again obeys both the original ten-minute deadline and the
two-minute Play window. Stop, Logout, session invalidation and normal operation bounds still apply. Session recovery keeps
its independent unlimited retry policy
for retryable authentication failures; playback exhaustion never blocks later
Search or Select. Non-retryable authentication failures retain their existing
fatal handling. Non-network load errors (including unavailable tracks and stale
queues) fail playback without replacing a healthy session.
An accepted fenced Stop, Logout, or service shutdown cancels the retained intent,
including during authentication/backoff/load. A successful new Select or queue load
re-arms recovery after a previous Stop, expiry or failure; stopped playback
is never re-armed. Pause and Resume edit the saved
intent during reconnecting; the centre button shows Play for a paused intent and
Pause for a playing intent. Stop remains available. These three controls also
accept the saved intent's playback generation in the current instance if STATUS
already exposed the replacement Load generation. Other commands keep their usual
generation fences and remain busy until recovery settles. Stop before a replacement
Player exists publishes a settled stopped view and resets the queue under the
admission lock, allowing a fenced local hand-off even without a grant. A second session loss carries the same intent
to the next attempt. Logout still owns credential erase;
no cancellation bypasses Player/helper retirement or `mutations_closed` checks.
Local playback and source-mode changes use the fenced hand-off Stop and run only
after settled release; this disarms resume even during authentication. Tapping a
source mode during normal Spotify playback also stops Spotify and then switches,
matching local playback hand-off (it no longer asks “Stop Spotify first”). Source
switch refusal checks run before requesting Stop and run again at execution. Bluetooth
route changes still refuse while Spotify owns audio (up to the ten-minute resume
deadline). The same BT route entry point is called by automatic polling as well
as taps; making it issue Stop would let a background poll cancel recovery without
a user request. A future explicit-route intent must separate those callers first.
Diagnostics contain no media identities, metadata, account data or tokens.

## v8.5 search inside a library list (planned, 2026-10-17)

Users can search inside Liked Songs, Albums and Playlists: a search field under the
list title filters the user's own items, not the Spotify catalogue. INFO advertises
integer `filter:1` when supported; a compatible UI without it shows no search field.
Older UI builds reject INFO containing the unknown `filter` capability: native
and UI must ship together (including the v8.5 capability/window parser changes).

```json
{"v":8,"command":"library_filter","instance_id":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","generation":31,"root":"liked","query":"water"}
```

- `root` is `"liked"`, `"albums"` or `"playlists"`; `query` follows the Search
  rules (nonblank, no control characters, 96 bytes). `generation` is the current
  catalog generation. Admission advances the catalog generation once and keeps the
  last good window while loading, like `search_categories`.
- Matching is case-insensitive substring (ASCII case folding; other code points
  compared exactly) over the title and the artist (tracks, albums) or owner name
  (playlists). Order is the collection's own order.
- Bounded scan: at most 2,000 liked tracks, 500 saved albums, 500 playlists; the
  window reports `scanning:false` once the bound or the collection end is reached.
  Results are capped at 200 matches.
- Completed scans are cached in RAM for the session, one per root, with a ten-minute
  TTL checked before reuse and on the session worker's existing idle wake.
  A new query against a fresh scan makes no provider requests. Session
  replacement/logout clears the cache. Only
  bounded row metadata and the validated playback/back cursors are retained, never
  response bodies or credentials. Incomplete/cancelled scans are not published.
- Liked metadata uses batches of at most 100 repeated entity requests (the
  extended-metadata protobuf supports batching); identity checks still apply.
  The metadata response byte cap scales from
  64 KiB per 20 entities to at most 320 KiB per 100; other responses keep their
  existing caps. Bodies are dropped after validation. For 2,000 tracks in
  200-track provider pages: 10 page requests + 20
  metadata requests = 30; a further continuation lookahead makes 31 if more tracks
  exist. Bootstrap/authentication is excluded. Cached queries use zero requests.
  Batch acceptance is covered by synthetic fixtures, not a new live-provider test.
- Playlist owner display names use a session-lived 64-entry LRU, including empty
  results from failed profiles. At most eight uncached profiles are attempted per
  scan, each with a one-second deadline; 404, 429, malformed or timed-out profiles
  contribute an empty owner name. Remaining uncached owners match on title only.
  Cached names can still match after that lookup allowance is exhausted. Owner
  display names are truncated at a UTF-8 boundary to 96 bytes; normal rootlist
  entries retain an empty public artist field.
- The entire scan still has a 30-second deadline; errors preserve the last good
  window. Each query records up to 200 positions in a shared, ordered scan.
  On expiry the cache drops its reference to the scan. A nonempty browser
  can still page its results, and a Liked queue can still use the original rows
  (roughly 0.5–1 MB) until it consumes the final cached block. An empty result
  keeps no reference to the scan. No swap or disk cache is used.
- Reply is a library window: `view:"filter"`, `title` = the query, plus the root in
  a new field `filter_root` (`"liked"|"albums"|"playlists"`). Liked matches expose
  selectable `tracks` (20 per page); album/playlist matches expose openable entries
  of kind `album` / `playlist`. `library_next` / `library_previous` page the
  matches; `library_open` opens a match exactly like the unfiltered list (the
  album/playlist context with Play/Shuffle); `library_back` from an opened match
  returns to the filtered window, and from the filtered window to the unfiltered
  root window (no provider request).
- Selecting a filtered liked track plays it in the Liked Songs context starting
  at that track (Next continues through Liked Songs), exactly as if it had been
  tapped in the full list.
- Errors: the usual `library_unavailable` / `library_limit`; a filter with no
  matches is a successful empty window.

UI: the list header is the title (e.g. "Playlists") with a search pill under it
("Search playlists"); tapping it opens the keyboard, a submitted query shows the
matches under the same header with the query in the pill and a clear (×) control
that returns to the full list. The range subtitle ("Your playlists 1-20") and the
Spotify logo are not shown on list screens.

## Default deployment floating-point ABI (2026-10-18)

Native and helper now default to static O32 FP64 NaN2008 hard-float. Historical
soft-float artifacts and measurements above remain historical evidence.
`DISC_FLOAT=soft` is the explicit fallback. Both hard executables require
PR_GET_FP_MODE FR=1 and FCSR NAN2008 at startup, failing closed otherwise.
Build, image and OTA gates validate the selected ABI; see docs/BUILDING.md.
The non-FP-heavy updater remains explicitly soft-float with its own SDK volume.

## v8.6 boot recovery wake and retry (2026-10-18)

A cold boot starts the service ~10 s after power-on with no Wi-Fi and a 2020 wall clock (no RTC; ntpd steps it after
Wi-Fi). Saved-session recovery keeps its unlimited policy (1 s doubling to 30 s), but a backoff now ends early when:
the network becomes usable: an IPv4 default route (`/proc/net/route`, destination and mask zero, RTF_UP) whose
interface's `/sys/class/net/<iface>/operstate` is `up` (or `unknown`). A wpa_supplicant disconnect keeps the route
and carrier and only turns operstate `dormant`, so the route alone misses Wi-Fi outages. Or the wall clock moves against the
monotonic clock by more than 30 s (NTP makes TLS validation succeed); or the UI sends `recovery_retry`. The next
backoff then restarts at 1 s. Both observations carry across recovery epochs, so a route or a clock step that arrives
during an attempt wakes the following backoff at its first sample. Backoff and saved sign-in
readiness checks sample immediately, recheck after a random 1–1000 ms, then sample
once per second while waiting. This spreads automatic wakeups after a common outage.
Manual retry still wakes the wait subject to the provider minimum. The existing signed-in
epoch monitor also samples route/operstate (normally once per second, 250 ms
while restoring playback), without a new
timer, and invalidates the AP session after three continuous seconds down. A
single up sample resets that debounce. No network sampling is added while
signed out; playback and authentication use the existing invalidation handoff.

INFO adds `capabilities.recovery_retry:1` on the resident service. STATUS may then include, only while
`phase:"recovering"` without a grant:

```json
"recovery":{"waiting_for_network":true,"retry_in_ms":16000}
```

`waiting_for_network` is the last backoff observation (no usable default route); `retry_in_ms` is the remaining backoff, 0
while an attempt runs. The command is `{"v":8,"command":"recovery_retry","instance_id":"<current>"}` and returns the
ordinary state envelope: `accepted:true` when a sleeping backoff was ended, `accepted:false` when an attempt already
runs (it is neither repeated nor cancelled), `stale_instance`, `busy` after shutdown fencing, or `not_recovering`
(signed in, signed out, restoring a track after authentication, or Logout pending). Stop/Logout/credential handling
are unchanged. Older UI builds reject the unknown capability: native and UI ship together. `resident_service_ready`
is printed once per process; recovery epochs rebind the socket without repeating it.

UI: the recovery screen's left pill is Try again (Wi-Fi while DISC has no Wi-Fi link; Stop only while a track is being
restored), Sign out on the right, centred alone for a native without the capability. The hint says "Waiting for
Wi-Fi..." (no link), "Waiting for the internet..." (linked, no route yet), "Trying again in N s" or
"Connecting with your saved sign-in...". A brief poll miss (each failed attempt
rebinds the socket) keeps the recovery screen instead of flashing the library, and a refused tap while connecting says
"Still connecting to Spotify..." rather than "Spotify unavailable".

## v8.4.1 track boundary inside an outage (2026-10-18)

A track can end from the RAM spool after Wi-Fi drops but before the AP session is seen invalid; its natural queue step
then fails (or never runs) and v8.4 found nothing resumable ("stopped"/"failed"), leaving playback idle and the queue
lost. Now the admitted natural step records a boundary: the queue's next occurrence made current without a Player start
(cached next or repeat-one replay). If the session is then lost (or is lost before the step runs, from the Player's
unconsumed natural completion), session recovery restores that next track from 0 through the normal restore path:
`reconnecting:true` with the queue retained, playing again if the outage since the track end is at most two minutes,
otherwise paused at the start of the track; the ten-minute bound also runs from the track end and its expiry surfaces
`playback_failed`. The boundary is dropped by a started load, Select, manual step, Stop/Logout, a completed or terminal
step and any non-network step failure (network-class: restore-retryable phases or kinds 4/14 other than
`track_unavailable`). A preflight-unavailable next track that the step skips moves the boundary to the following
occurrence (same track-end time). A manual Next/Previous records its own target the same way (an outage during its load restores that track from 0,
not the one it left) and drops the last active snapshot. An accepted Select of another row is the newest intent: it
drops the boundary and the last active snapshot, stops the old queue's natural progression, and until it starts its
track (or a Stop or queue step supersedes it) every recovery candidate is fenced; a session lost meanwhile surfaces as
failed playback, never the previous track or its queue. A next track that needs a page is resolved by the step first: once the page is supplied (provider, or a filtered
Liked block from the in-memory scan) the boundary moves to that track before it is prepared. Only a page that was never
supplied (end of the cached window, radio, during the outage) cannot continue offline:
the next epoch shows failed playback instead of a silent idle. No protocol fields change.

## v8.7 native resilience (2026-10-19)

Saved-login refusal keeps the resident service and catalog socket alive. Refused
login and failed Logout both retain `phase:"signed_out"`, `grant_present:false`
and `busy:false`. By default, v7 and v8 STATUS expose the plain signed-out
shape: `state.error:null`; when `authorization.id == 0`, its phase is `"idle"`.
This includes `logout_failed` (erase or playback cleanup failure), so existing
strict UI parsers can keep polling and offer Authorize or Logout. No new state
keys are added. Mutation replies also use this compatible signed-out shape.

INFO requested with v8 advertises `capabilities.auth_recovery:1`; v7 INFO omits
it. A client that understands this capability may opt in on each v8 STATUS
request with `{"v":8,"command":"status","auth_reason":1}`. Only this request
exposes a non-null `state.error` while `phase:"signed_out"`: `credentials_refused`
(including revoked credentials and HTTP 401/403), `premium_required`,
`client_banned`, `authentication_failed` (other nonretryable authentication
failures), or `logout_failed`. Authorization ID zero still has phase `"idle"`.
The key is optional, accepts only integer 1, and is rejected on v7 or any command
other than STATUS (including INFO); null, booleans and other values are invalid.
Opt-in does not persist across requests and does not change other error states.

A non-Premium product update during sign-in or playback produces the same
`premium_required` refusal. The service retires the affected session, clears
any pending playback restore and stays available for Logout or Authorize.
It does not retry that grant automatically during this run.

Logout erases the saved vault; Authorize also erases a refused or unreadable
vault before starting a new pairing attempt. Neither requires a service restart.
Erase failure allows another Logout/Authorize attempt. Erase pins and locks the
private directory and unlinks only `credentials.vault`, `key.bin` and generated
`.vault-` temporary names (32 lowercase hex digits), without reading or decoding
them, following symlinks or recursing into directories. Other entries survive.

Transient DNS/connection/EOF/incomplete-response failures, timeouts, HTTP 429
and 5xx retry without abandoning the grant. Backoff uses full jitter from zero
to an exponential ceiling (1 s doubling to 30 s). Only a session healthy for
at least 60 s resets that ceiling; network/clock/user early wakes retain the
v8.6 reset policy. The HTTP client retries a 429 at most twice inline, waiting
1–10 s per retry. It adds up to 1 s of random delay after the greater of
1 s and the provider minimum, using only the time left before the 10 s cap.
Only the minimum is shared across requests. Longer provider delays go
straight to saved authentication backoff. The final 429 carries the provider
minimum capped at 30 s. Saved sign-in recovery adds its jitter after that
minimum, so the total wait shown in `retry_in_ms` can reach 60 s.
A route or clock change during the minimum keeps the scheduled spread.
Try again skips only the jitter. Logout and shutdown interrupt the entire
wait. Retrying calls record up to eight host deadlines per client across cancellation,
keeping the longest waits. Single-shot calls respect these deadlines.
Categorized search and artwork also record a host deadline after HTTP 429
(1–30 s, based on the provider hint). They return the original failure
without sleeping or retrying. A throttled artwork host does not block
search, or vice versa. Other single-shot calls do not add deadlines.
Audio range requests retain their separate 10 s maximum and support
cancellation during that wait.
For a Login5 protocol timeout, too many attempts or a request to try again
later, each of up to two retries waits 3 s plus 1–500 ms of jitter. A third
transient reply keeps the existing 3 s cooldown before reporting failure.
Permanent refusals return immediately.

Helper failures fence playback while auth/catalog and
Logout remain available. A refused decoder or loader thread fails playback
and permits a later selection to retry. Closing the player observes the
decoder thread directly. A reaper takes ownership of an abandoned join.
If the OS refuses the reaper thread, the running service keeps the join
and its slot in an async task. STATUS must not claim a completed join
before it is observed. At most three
Player owners (including joins still outstanding) may exist; additional playback
is refused as failed playback until cleanup releases an owner slot.

### v8.7 UI side (2026-10-19)

**Discovery.** The UI still sends its first INFO as v7, so a legacy v7 native is never asked anything else. When that
reply pins a v8 native (`page` > 5, the same test that already moves every other request to v8), the same
`cat_step` exchange sends one `{"v":8,"command":"info"}` on a new connection. Its reply replaces the v7 one and is the
only source of `auth_recovery`; the client stays busy with the one INFO command until it arrives. `auth_recovery:1` is
a known capability key. Any other unknown key, or another level, is still refused. If the v8 INFO gets a reply that
does not parse (for example `unsupported_version`), that discovery fails like any bad INFO and later discoveries stay
v7 (`info_v7_only`). The UI then runs without `auth_recovery` and never opts in, as described under fallback below. A transport miss on
the second connection fails the INFO; v8 is tried again next time.

**STATUS opt-in.** By default, native shows a refused saved login as a plain signed-out state:
`phase:"signed_out"`, `error:null`, and `authorization.phase:"idle"` when the id is 0. `logout_failed` is
shown the same plain way. A UI that knows `auth_recovery` adds `"auth_reason":1`
to a v8 **STATUS** request, and to no other command: `{"v":8,"command":"status","auth_reason":1}`. Only that STATUS
reports `error` as `credentials_refused`, `premium_required`, `client_banned` or `authentication_failed` (or
`logout_failed`) while `phase:"signed_out"`. The UI never sends the key without the capability, because an older native
may refuse an unknown request key; it sends plain `status` instead (v7 or v8, as before).

**Parser rules.** A reason in `signed_out` is accepted only in the reply to an opted-in STATUS (`status_auth_reason`),
and only with all of the following:

- no grant, not busy, no load queued;
- no rows, offset, query, paging or library.

The attempt phase may then be `"error"` with id 0 as well as `"idle"`. Without the opt-in, any non-null error in
`signed_out` is refused exactly as before. Other commands' replies (Authorize, Logout and so on) cannot opt in, so they
show the refused state plain. While such a reply shows the same state (same catalog generation, still signed out and
idle), the client keeps the last opted-in reason, so a refused tap does not flash the plain sign-in screen. Any other
state drops it, and the next opted-in STATUS is the truth.

**Actions.**

| State | Screen | Buttons |
|---|---|---|
| `premium_required` | "Spotify Premium needed" | Sign in (Authorize), Sign out (confirm, then Logout) |
| `credentials_refused` | "Saved sign-in refused" | Sign in (Authorize), Sign out (confirm, then Logout) |
| `authentication_failed` | "Couldn't sign in" | Sign in (Authorize), Sign out (confirm, then Logout) |
| `client_banned` | "Spotify can't be reached from DISC right now" | Try again (Authorize), Sign out (confirm, then Logout) |
| `logout_failed` | "Couldn't sign out" | Try again (Logout, which the user already confirmed) |
| `vault_failed`, `vault_unconfirmed` or `save_unconfirmed`, with `auth_recovery` | Existing title | Sign in (Authorize), Sign out (confirm, then Logout) |

Without Wi-Fi, the UI replaces the Authorize action with Wi-Fi settings. Sign out and the `logout_failed` retry
both work offline. A refused sign-in can remain on disk, and `logout_failed` means removal was not confirmed.

`recovery_retry` is never sent from these screens. Logout carries the pinned instance and the current playback
generation. After an accepted erase, the UI holds its controls until the next STATUS rather than releasing them on the
reply itself.

**Fallback.** Without `auth_recovery` (a v8.6 or older native, or `info_v7_only`), the vault states keep the previous
screen. Restart Spotify sends `recovery_retry` (v8.6) or Authorize. If native refuses, the screen offers Restart Riffnook (or Restart DISC when the init script is unavailable). It never opts in, so a refused saved login shows the plain "Listen on DISC" screen with Sign in.


## v8.8 error diagnostics and service restart (2026-10-19)

v8 INFO additionally advertises `recovery_reason:1`, `reconnecting_reason:1`,
`playback_failure:1`, `process_uptime:1`, and `status_detail:1`. v7 INFO retains
its existing capabilities. These flags require an updated INFO parser: existing
strict clients should retain v7 discovery until they support v8.8 discovery.
No new STATUS key appears by default, including mutation/refusal replies.

After discovery, request `{"v":8,"command":"status","detail":1}` for diagnostic
STATUS, or `{"v":8,"command":"info","detail":1}` for process information.
`detail` must be integer 1, only on these two v8 reads; null, duplicate, other
values and use on other commands are refused. It is independent of `auth_reason`.
The request-local opt-in does not change later connections or mutation replies.

While recovering, diagnostic `state.recovery` adds `reason`, `attempts` (u32,
failed authentication attempts since recovery began, saturating), and, only for
`rate_limited`, `retry_after_ms` (the capped provider floor, not a new timer).
Reasons are `no_network`, `clock`, `dns`, `unreachable`, `rate_limited`,
`server_error`, `session_lost`, `unknown`. Live unusable route/operstate takes
precedence, then an untrusted wall clock (before the reproducible build epoch,
2025-01-01 fallback) or certificate-time failure, then the classified error.
DNS is resolver failure; unreachable is connection/TLS failure or timeout;
server_error is HTTP 5xx or malformed response; session_lost is AP invalidation.
No provider error text is sent. Successful authentication resets the failure
count. During track restoration `state.reconnecting_reason` uses the same enum.
When failed, diagnostic `playback.failure` is `helper`, `decoder`, `sink`,
`network`, `unavailable`, or `unknown`; absence means no failure. The legacy
Player Unavailable event conflates media-open and decoder-open errors and is
therefore `unknown`; only positively classified track availability is
`unavailable`. Runtime decode/sample failures are `decoder`, helper transport
failures `helper`, and remaining local output failures `sink`.

Diagnostic INFO adds `uptime_ms`, monotonic process uptime across session epochs.
`started_at_boot` is deliberately omitted: native cannot establish rcS provenance
or whether this launch follows a supervisor crash. A UI detects process restarts
by uptime decreasing against elapsed monotonic UI time; repeated decreases in a
short observation window indicate a suspected crash loop. Session `instance_id`
changes alone are not crash evidence. No wall clock or 64-bit atomic is required.

`S99disc_spotify capabilities` prints `restart`. `restart` holds one control lock
across stop and start, waits 20 s after TERM, and only then may KILL the exact
snapshot-verified native owner. Plain stop never KILLs. The old supervisor must
retire before the stop marker is cleared; start waits up to 60 s for a stop-marked
supervisor (including a previous STOP_PENDING). Restart rotates the checked
private `native.log` to `native.log.1` after retirement, before the new launch.
Success is one `RESTARTED_OWNED_ONLY` line only after new custody is recorded;
it does not prove socket readiness, audio, or successful Spotify authentication.

UI callers should set `DISC_SPOTIFY_START=ui` on start/restart. This skips arming
the 30 s update health trial: a user restarting a hung trial must not create a
fresh chance to mark that trial healthy. Boot's existing first-owner trial and
its identity fencing remain unchanged. The current parallel UI branch will adopt
this verb and environment flag later; its old stop/start sequence remains valid.

## v8.9 source quality (N-13 / #33)

The native player prefers a provider-listed 320 kbit/s Ogg Vorbis source,
then 160 and 96 kbit/s. This changes the v8.1 preference (160, 96, 320).
The same restrictions, identity limits and preparation deadline apply.
An explicit key refusal or insufficient RAM for an eligible source can
go to the next distinct file. Admission checks estimated size when duration
is credible, then checks the exact file before playback. If RAM is the
reason no file fits, the row remains retryable. A transport failure still
aborts the attempt. The player receives only the admitted file.

This is a source-selection policy. Requests, responses, capabilities, error
codes, and the PCM output format are unchanged.

## v8.10 seeking on a live stream (#65)

The native streaming reader can keep its current Ogg parser, buffered
packets and contiguous verified byte range when the target falls strictly
past every packet already acquired. Published ranges of the private spool
stay fixed. The reader can also return to one of at most 128 verified page
boundaries in this stream. Each follows a complete audio page with no
partial or queued packet. It preserves the Vorbis setup and start bound,
restores the previous block size and granule, and accounts for every byte,
page and packet through that point. The next page must still pass sequence,
CRC, continuation and timing checks.

Every packet before the chosen boundary must end strictly before the
target, so seeking to a packet end still selects that packet. A seek to
zero, a fresh reader, a failed or finished stream, and a backward seek
without an eligible boundary all start from BOS. The exact profile always
replays from BOS.

A new proof epoch still invalidates the old completion snapshot. The
reader must process the remaining pages and verify the actual suffix
and EOF. Every nonzero seek still clears continuous-prefix evidence.
The wire protocol, cancellation, seek acknowledgement and natural
completion rules are unchanged.
