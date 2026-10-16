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
- `save:1`: **only after a live collection write AND matching contains readback
  have succeeded in this authenticated service instance**. Initially absent.
  Fixtures do not enable it in a shipping process. A coordinator can qualify
  via a directly issued fenced `save` request; refresh INFO afterward. Logout,
  queue reset, and a failed save remove qualification. No qualification is
  persisted. This deliberately leaves Like disabled in an unqualified UI.
- `seek` is absent: the Player has a seek operation, but this adapter has no
  qualified controller/flush/rebase transaction. `seek` requests are refused.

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

Provider HTTP bodies remain limited to 64 KiB; context roots to 64 pages and
256 inline tracks; URLs/cursors to 2,048 bytes. Search/Liked retains eight
cursor checkpoints, library browser at most 64. Queue retains 32 previous
occurrences, current, and one 20-track window (53 total); staged metadata cache
at most 73 distinct identities. No whole-library shuffle or collection scan is
allocated. Previous beyond the cursor ring replays a mutable root and may
report a changed catalog. These bounds do not claim a total RSS measurement.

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
offset,data_b64,eof}`. Caps 32,768 / 98,304 bytes; bounded cache 384 KiB. These
handles retain instance/catalog/art-epoch fencing and now playback binding.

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
native client ID and library scopes. No keymaster fallback is attempted. Neither
collection permissions nor keymaster scope minting has been tested live for the
user's account by this implementation. Hence the guarded save advertisement.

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
metadata-listed Ogg Vorbis file in **160, 96, 320 kbit/s** order. It then tries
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
