# disc-audio

A standalone Cargo binary converting the native service's DSCP v2 PCM stream to
the stock AirPlay receiver at `127.0.0.1:5000`. The service owns the helper process,
starts it through a held executable FD and sends private DABR v1 configuration on
stdin (parent PID/UID, local epoch, socket path and receiver public key). The
helper reports bounded public lifecycle JSON on stdout. It takes no ordinary CLI
arguments; `--self-check` runs pure accounting/startup/DACP checks without network
or crypto. See [native architecture](../native/README.md) for service CLI and
the [v8 IPC contract](../native/CONTRACT-v8.md).

## Build and test

```sh
scripts/build-helper.sh         # build/helper/disc-audio, build.log, SHA256SUMS
scripts/test-native.sh          # Linux fixtures, helper self-check and volume tests
```

`Cargo.lock` pins libc/OpenSSL/serde/serde_json/cc and their transitive dependencies. `build.rs`
compiles the six C units (`alac352`, `alac_tail`, `pcm_packetizer`, `rtp_audio`,
`rtsp_parser`, `transport_value`) directly. Neither frozen rlibs nor a prebuilt
archive is required. C sources match the frozen inputs used for the original
six-member archive. `src/mips_entry.rs` retains the MIPS layout/signature assertions;
only its architecture guard is relaxed for host self-check builds.

The Rust bridge/control files come from `functional-integration/receiver-volume`;
crypto/transport come from the exact frozen `bridge-mips-inputs-1` bundle.
The original import adjusted include/module paths and the host-only wrapper cfg;
the current helper also includes the OPTIONS keepalive and DACP controls below.
See `IMPORT.json` and [build comparison](../native/REPRODUCIBILITY.md) for import provenance.

The sender activates the stock owner through existing POSIX `/player` mqueue
mode 10, performs RTSP setup, RSA-OAEP(SHA-1) wrapping of a fresh AES-128 key,
and packet-scoped AES-CBC encryption of ALAC-framed 44.1 kHz/16-bit/stereo PCM.
After RECORD it sends **`SET_PARAMETER volume: -24.000000`** and requires a
correlated acknowledgment before readiness/data admission. It retains bounded
startup and I/O deadlines, explicit flush/stop accounting, and cleanup ownership.
The stock receiver continues to own the actual DAC/output path.

The volume fixture is adapted from `receiver-volume/test_volume.py`: its four
Rust tests exercise the actual extracted request/budget methods, and a Python
check enforces RECORD → volume acknowledgment → ready/data ordering. Historical
builder AST and donor custody comparisons stay in the research archive; they
do not test this new Cargo build. The pure helper self-check covers additional
PCM accounting and startup budget cases. These do not establish live receiver
compatibility or audible output.

## Receiver public key provenance

`native/service/src/receiver-public.pem` is a **public** 2048-bit RSA key with
exponent 65537, exported as SubjectPublicKeyInfo (SPKI). The service embeds it and
sends it to the helper; the helper checks the SPKI fingerprint before use.

The research function `stages/stock-airplay-receiver-qemu-v1/receiver-audio-v5.py`
`public_receiver_pem()` derived it from the stock FiiO `mq_player` binary
(4,601,368 bytes, SHA-256
`a5a6740435758bb3f3d008a4306c93a463c6634318957bbf32086bd7b00fabbc`).
It parsed the key region at offset `0x42ced0` (1675 bytes) in private RAM,
retained only the public modulus/exponent and encoded a new SPKI object.
The stock binary and private region are neither needed nor included here.

- Public SPKI DER: 294 bytes, SHA-256
  `e14bc3d4793ca6f8be156fc07c4d41ef22faa082fb88308f3d8426daa5a39ede`.
- Public PEM: 451 bytes, SHA-256
  `27b5264d9ead993919bc62c241df7210fbfc507497256f9bbaaceb5741a36ea2`.

Do not replace this with an account key or arbitrary AirPlay key. New firmware
receiver keys require a separately reviewed public-key compatibility change.

The helper's bridge, control and C units retain **GPL-3.0-or-later** notices;
the crypto/transport support and dependencies retain their original licenses.

## DACP hardware controls (UI-8)

After RECORD and the initial volume ACK, each DSCP START creates a DACP worker.
It binds **127.0.0.1 on an ephemeral TCP port** and runs the foreground child:

```sh
/usr/bin/avahi-publish -s iTunes_Ctrl_56B29BB6CB904862 _dacp._tcp PORT
```

The existing RTSP DACP-ID/Active-Remote values and **five-second OPTIONS
keepalive remain unchanged**. There is no new device-input reader or volume
handler. Physical keys/rim behavior and audible volume still require hardware
qualification; see [receiver research section 4](../docs/research/receiver-spin.md#4-dacp--ui-8).

### Why loopback works for this stock receiver

Avahi resolves the service, but this `mq_player` uses **only the resolved port**;
HTTP goes to the stored **RTSP peer IP**, which is 127.0.0.1 for this helper.
Offline disassembly of the stock binary identified in the research confirms:

- Resolver `0x615d54` passes the ID and port to `0x60fb08` at
  `0x615e60..0x615e68`; it does not pass the resolved address.
- `0x60f984..0x60f9ac` copies the RTSP connection's family, scope and IP string
  into the DACP record (`0x8b1e24` for the IP string).
- `0x60e84c..0x60e8a8` uses that stored string and discovered port for
  `getaddrinfo`, followed by `connect` at `0x60ea68`.

This also matches the [upstream port callback](https://github.com/mikebrady/shairport-sync/blob/86174aa27ebe7b098a86b0b85d32367e4feaf304/mdns_avahi.c#L85)
and [stored sender address](https://github.com/mikebrady/shairport-sync/blob/86174aa27ebe7b098a86b0b85d32367e4feaf304/dacp.c#L168).
The service can advertise the device's LAN hostname without the listener binding
that address. Only 127.0.0.1 peers are accepted; there is no LAN control endpoint.
Confirm the destination on hardware if the stock receiver/firmware changes.

The extracted stock `/usr/bin/avahi-publish` is a separate ELF, **not a BusyBox
applet**. Its embedded help and getopt string (`hVsavRd:H:f`) explicitly support
`-s <name> <type> <port> [<txt...>]`. The supplied stock BusyBox applet inventory
contains no Avahi applet. No daemonize/no-fail flag is used. The child owns the
Avahi entry group through its D-Bus connection; SIGTERM/close withdraws it. A
100 ms grace precedes kill/reap. Linux `PR_SET_PDEATHSIG=SIGKILL` plus the parent
PID race check also closes publication if the helper aborts/is killed; RAII
covers normal completion, cancellation and unwinding. The worker monitors child
exit and makes at most three restart attempts (250 ms backoff) per START,
retaining the same listener port and pinned native identity. After exhaustion it
withdraws/closes this optional surface. Avahi startup, discovery and name-collision
behavior still require coordinator device checks.

### Bounds and fencing

One worker serializes requests; no task/thread is spawned per connection. All
HTTP, catalog discovery and publication work runs outside the PCM path. A
connection has a 100 ms header deadline and a **single 400 ms total deadline**,
10 ms cancellation polling (25 ms reserved for the HTTP reply), a 2,048-byte header cap and at most 16 unique
headers. It accepts only HTTP/1.1 GET for the six transport paths, one Host and
one exact Active-Remote value (`1986535575`). Duplicate headers, nonzero bodies,
chunking, pipelining in the received header buffer and unknown routes are refused.
One connection serves one command and closes; later bytes are never interpreted
as another command. Replies have zero body: 204 for native admission/no-op,
400/403/404 for invalid input, 409 for catalog failure/refusal. A 204 is not
playback completion or proof of audible output.

Native IPC uses `/usr/data/disc-spotify/catalog.sock`, one LF-terminated JSON
request per connection, at most 512 request bytes including LF and 32,768 reply
bytes including LF, nonblocking connect/read/write and the same deadline. Each
connection verifies **both PID and UID** against the authenticated DSCP parent's
private configuration. INFO pins the native `instance_id`; STATUS pins the
nonzero **playback generation once per START**, allowing startup `load_pending`
and `phase:"loading"` even after `load_pending` clears. Loading keys still get
409; the worker never repins when playback becomes ready.
This is intentional: on this baseline **`cfg.generation` is a helper-local epoch,
not the playback generation** (`managed_audio.rs` seeds it with 1). Each command
rechecks INFO and STATUS, refuses changed instance/generation, busy/loading/
failed/pending playback or a phase other than playing/paused, and sends exactly
`{v:8,command,instance_id,generation}`. It never substitutes catalog generation,
repins on a key, retries a refused/uncertain mutation or fabricates success.

| DACP path suffix | Native command |
| --- | --- |
| `playpause` | playing → `pause`; paused → `resume` |
| `pause` | playing → `pause`; paused → no-op |
| `play` | paused → `resume`; playing → no-op |
| `nextitem` | `next` |
| `previtem` | `previous` |
| `stop` | playing → `pause`; paused → no-op |

Mapping stop to pause retains the resumable selection and avoids native stop's
progression-disarming semantics. Next/Previous still need native queue support
(`DISC_SPOTIFY_QUEUE=1`) and available queue history. Catalog/publication failure
disables this optional control surface without poisoning audio. The worker is
canceled/joined and publication removed **before RTSP TEARDOWN**, and on all
session error paths. An already-sent mutation reply and its HTTP ACK may drain
under the original 400 ms deadline during session cancellation; no new native
request is started after cancellation. Playback DATA and the OPTIONS keepalive never wait for it.

### Host checks and hardware handoff

The helper `--self-check` retains its pure/no-network behavior and adds parser,
token, stop-mapping and generation checks. The Linux integration target runs the
production module against a fake catalog socket and fake publisher. The existing
volume-test entrypoint also runs it, so `scripts/test-native.sh` includes it:

```sh
# Inside the same Linux build image/registry mounts used by test-native.sh:
cd helper
cargo test --offline --locked --test dacp -- --test-threads=1
```

Fixtures cover malformed/duplicate/oversized input, fragmented HTTP, slow header
expiry, exact v8 fields, command/no-op mapping, playback-vs-catalog generation,
stale instances/generations, native refusals/uncertain replies without retry,
peer PID/UID checks, bounded cancellation, publisher TERM/KILL/reap, helper
exit without Drop, full source-shaped native v8 INFO/STATUS (nullable duration,
library, artwork and capabilities), exact BusyBox wget bytes, loading-phase pin,
post-refusal recovery, bounded publisher restart/exhaustion and panic diagnostics.
They do not establish physical key delivery or mDNS discovery.
Run `scripts/test-native.sh` and `scripts/build-helper.sh` as usual too.

The worker and each request have unwind boundaries (`panic="unwind"`). Failure
logs use bounded JSON lines on **helper stderr**, with event `disc_dacp_v1`, phase
`pin|publish|request|forward|worker`, static result and numeric `code`. No request,
reply, panic payload or account data is logged. Request panics get HTTP 500 and
the listener continues. Worker panics log and withdraw this session's control
surface; audio continues independently. `publish/exited` code is Linux's raw wait
status (exit 7 = 1792, SIGKILL = 9); `publish/spawned` code is the port. Spawn
errors record errno. Invalid catalog JSON produces `forward/invalid_json`.

Round-2 baseline evidence: the full-shaped JSON + BusyBox request regression
passed before the fix; `loading` without `load_pending` failed pin. Publisher
exit previously ended the worker silently, and helper main's global panic hook
suppressed thread panic messages. These are host/source findings: the exact cause
of session A's publisher/listener disappearance remains unproven until fresh
helper stderr distinguishes publisher exit, worker panic or another failure.

Coordinator-only device plan (no device was accessed during implementation):

1. Install the built helper through the usual coordinator-controlled procedure;
   verify `sha256sum /opt/diskos/bin/disc-audio` against build output. Start native
   with managed audio and queue enabled. Before first selection, set up capture:

   Native `managed_audio.rs::drain` deliberately **discards helper stderr**.
   For diagnosis, stage a compatible `strace` if absent, attach to the persistent
   helper **before selecting a track**, and capture its stderr writes:

   ```sh
   HELPER_PID=REPLACE_WITH_HELPER_PID
   strace -f -e trace=write -s 256 -p "$HELPER_PID" -o /tmp/dacp-writes.log &
   TRACE_PID=$!
   ```

   Keep this capture separate from untraced timing/audio acceptance; it adds
   ptrace overhead. `/run/disc-spotify/native.log` alone cannot show DACP events.
2. Select a known multi-track queue in UI. During audible playback, run `avahi-browse -rpt _dacp._tcp` and
   `netstat -lntp`. Expect `iTunes_Ctrl_56B29BB6CB904862`, one advertised ephemeral
   port, and `127.0.0.1:PORT` listening (no LAN bind). `ps` should show the exact
   foreground `avahi-publish -s ... PORT` child. Repeat after a track transition:
   the previous child/port must be gone and a fresh session published.
3. With the freshly observed port, use the coordinator's exact BusyBox request
   **without piping output into head**, retaining headers and exit status:

   ```sh
   PORT=REPLACE_WITH_CURRENT_PORT
   wget -q -S -O - --header="Active-Remote: 1986535575" "http://127.0.0.1:$PORT/ctrl-int/1/nextitem" >/tmp/dacp-body 2>/tmp/dacp-headers
   RC=$?
   cat /tmp/dacp-headers
   echo "wget_exit=$RC"
   ```

   Expect HTTP 204, exit 0, then one native track/generation transition. A 204
   confirms admission only. Rediscover the port after each Next/Pause because
   they can tear down this session. Test a wrong token first (403), an unknown
   suffix (404), then the authenticated request on the **same** port: refusals
   must preserve the child/listener. A loading/pending request gets 409 without
   closing the listener. BusyBox 1.36's GET sends Host (including port),
   User-Agent: Wget, Connection: close and Active-Remote; no Accept header:
   [upstream request writer](https://github.com/mirror/busybox/blob/1_36_stable/networking/wget.c#L1156-L1214).
   Repeat `previtem`, `playpause`, `pause`, `play`, `stop` where the session remains
   active; keep native admission, generation and completion evidence separate.

   Select another track and watch immediately through 30 seconds: publication
   must appear even if START initially observes `loading`. In a separate stable
   session, record the avahi child PID/port, `kill -TERM CHILD_PID` (only that
   child), and expect `publish/exited` followed by `publish/spawned` with a new
   child on the **same** port within about a second. The helper/audio session
   must survive. No more than three restart attempts occur in one START.
   Stop only the tracer with `kill -INT "$TRACE_PID"`, then inspect
   `/tmp/dacp-writes.log` for `write(2, ...disc_dacp_v1...)`. Retest without tracing.
4. While playing, exercise the physical play/pause, Next and Previous keys one
   at a time; compare UI/track and audible behavior with the deterministic request.
   Test rim/volume separately by ear: no rim/volume event translation is added.
   Observe native status through the UI/catalog diagnostics and the existing log
   `/run/disc-spotify/native.log`; keep admission separate from completion.
   If direct GET works but a key does not, physical DACP emission remains the
   blocker. If available, capture loopback HTTP to distinguish no emission,
   refusal and a successful command. Play for over 30 seconds and confirm that
   the receiver CPU remains at its keepalive-fixed baseline.
5. Pause from UI/key, wait, and check that service/port/child disappear. Resume
   through UI: a fresh service must appear. Stop playback/native and test helper
   SIGKILL in a separate coordinator-controlled run; the publisher must exit and
   Avahi must remove the service (allow mDNS cache propagation).

**Open device questions:** do the actual keys emit DACP while AirPlay is active,
and does the receiver continue emitting after TEARDOWN? This baseline's helper
process **persists on pause**: DSCP STOP tears down RTSP, `serve_one` returns and
`run` prepares/listens for the next START. This implementation removes DACP at
that STOP, so hardware play-from-pause is **not implemented**. A follow-up could
retain a paused-generation listener/publication in the resident helper, permitting
only fenced resume after STATUS confirms that same paused playback; replace it
on the next START and remove it on stop/new generation/service death. That also
requires proving the receiver retains its DACP association after TEARDOWN. If it
does not, another stock input route or a retained RTSP session would be needed.
