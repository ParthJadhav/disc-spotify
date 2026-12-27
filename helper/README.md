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

At launch and before a stream, the sender checks the stock receiver with
RTSP OPTIONS. Only a refused connection permits one mode 10 request on the
existing POSIX `/player` queue within that check. A replacement helper can
therefore use a running receiver without resetting it. An invalid response
after connection fails the check without switching modes or retrying.
The receiver may still be closing the previous stream. A disconnect or I/O
failure before the first reply byte allows one more readiness OPTIONS on
a fresh connection. Both attempts share 1.5 seconds within the original
launch or START deadline. A partial reply ends the check. No media request
or mode switch is repeated.
If launch fails here, the helper reports phase 7 and the elapsed time.
The 750 ms control deadline during playback is unchanged.

The sender performs RTSP setup, RSA-OAEP(SHA-1) wrapping of a fresh AES-128 key,
and packet-scoped AES-CBC encryption of ALAC-framed 44.1 kHz/16-bit/stereo PCM.
After RECORD it sends **`SET_PARAMETER volume: -24.000000`** and requires a
correlated acknowledgment before readiness/data admission. It retains bounded
startup and I/O deadlines, explicit flush/stop accounting, and cleanup ownership.
The stock receiver continues to own the actual DAC/output path.

If native abandons START, it shuts down the DSCP socket. The helper checks
for that disconnect while waiting for the player queue, retrying a refused
connection and negotiating RTSP. A disconnected client cancels setup and
the helper exits through its existing failed-stream cleanup. The next Play
can start a fresh helper after retirement. No extra reader consumes queued
PCM. The 4-second START budget and 25 ms network wait slices still apply.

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

After RECORD and the initial volume ACK, **each DSCP START** creates a fresh
worker. It waits up to 15 seconds for native STATUS to report settled
playing/paused, nonzero playback generation and no busy/load/control/failure
flags. INFO identity is fixed during that wait. Each catalog attempt is capped
at 400 ms; retry backoff is 250 ms, 500 ms, 1 s, then 2 s; stop/cancellation is
polled every 10 ms. All discovery runs outside PCM/START admission. This covers
pre-playing and transition phases and subsequent sessions in a resident helper.
The helper-local RTSP epoch is **not** native playback generation.

Once pinned, the worker binds **127.0.0.1 on an ephemeral port** and starts its
own executable as `disc-audio --dacp-publish PORT`. This isolated child uses
vendored libdbus and the fixed stock system bus socket
`/var/run/dbus/system_bus_socket`. It creates an Avahi EntryGroup only on
**wlan0 / IPv4**, with service `iTunes_Ctrl_56B29BB6CB904862`, `_dacp._tcp`,
domain `local`, the normal daemon hostname and no added address records.
There is no fallback to `lo`, unspecified interfaces or IPv6. The stock
`avahi-publish` has no interface/protocol flags; it is no longer used.

The child pins the unique Avahi daemon owner and acknowledges actual group
establishment to the worker on a private pipe. Lost daemon/group causes child
exit. The worker keeps its HTTP listener and native pin during **up to 30 seconds
per outage**, retrying with the same 250 ms–2 s backoff. A hung child also times
out; a successful establishment resets the outage budget. The helper never
restarts avahi-daemon. Session stop cancels/joins the worker and withdraws the
group before RTSP TEARDOWN. Child cleanup uses TERM, a 100 ms grace, then
KILL/reap; Linux PDEATHSIG plus the parent PID race check handles helper death.

The five-second RTSP OPTIONS keepalive runs on the existing control socket.
After the DATA acknowledgement the helper sends one OPTIONS and reads its
reply in the same poll loop that services audio. DATA can continue while
the reply is incomplete. The 750 ms deadline includes the write and all
partial reads, even if no further audio arrives. There is no new thread or
retry. FLUSH and STOP wait for the checked reply and recheck pending UDP
requests before discarding or padding any audio. A malformed or overdue
reply still ends the session. DACP-ID and Active-Remote stay unchanged.
There is no input-device reader or rim/volume handler. Physical delivery and
mDNS behavior still need coordinator qualification. The [round-3 static
analysis](../docs/research/dacp-avahi-round3.md) identifies mq_player's watchdog
kill command and a conditional initialization defect. Excluding loopback
publication is a candidate mitigation; the exact observed trigger remains
unproven. In particular, the stock COLLISION callback's direct command only
starts the daemon; the separate not-running watchdog kills/restarts it.

### Why loopback HTTP works

Offline stock analysis shows the DACP resolver (`0x615d54`) passes **only ID and
port** to `0x60fb08` at `0x615e60..0x615e68`. `0x60f984..0x60f9ac` saves the RTSP
peer family/scope/IP, and `0x60e84c..0x60ea68` uses it for HTTP getaddrinfo/connect.
Thus the advertised LAN address is not the HTTP destination: the RTSP peer is
127.0.0.1 here. Discovery is still required to learn the port; a matching RTSP
DACP-ID alone does not give it. No LAN HTTP control endpoint is opened.

### Request bounds and fencing

One worker serializes connections without per-request threads. Headers have a
100 ms deadline, a 2,048-byte cap and at most 16 unique headers. A **single
400 ms total deadline** covers a request/catalog transaction/HTTP reply, with
25 ms reserved for that reply. Only HTTP/1.1 GET, one Host and the exact
Active-Remote `1986535575` are accepted. Duplicate headers, nonzero bodies,
chunking, received pipelining and other endpoints are refused. Authentication
precedes route lookup: a wrong/missing token yields **403 even for an unknown
route**; an authenticated unknown route yields **404**. Malformed HTTP yields
400. Replies have zero body: 204 for admission/no-op, 409 for catalog refusal,
500 for a caught request panic. One connection handles one command and closes.

Catalog IPC uses one LF-terminated v8 JSON request per Unix connection (512-byte
request and 32,768-byte reply caps), with authenticated parent PID **and UID**
checks. INFO and STATUS are rechecked on every command. A changed instance or
generation, loading/busy/pending/failed state or any phase except playing/paused
gets refused. Commands send exactly `{v:8,command,instance_id,generation}`;
there is no key-triggered re-pin or mutation retry. An already-sent mutation
reply/HTTP ACK may drain under the original deadline during teardown, with no
new native request after cancellation. A 204 proves admission, not completion
or audible output.

| DACP suffix | Native command |
| --- | --- |
| `playpause` | playing -> pause; paused -> resume |
| `pause`, `stop` | playing -> pause; paused -> no-op |
| `play` | paused -> resume; playing -> no-op |
| `nextitem`, `previtem` | next, previous |

Stop maps to pause to retain resumable selection. Next/Previous require queue
support (`DISC_SPOTIFY_QUEUE=1`) and available history. Catalog/publication
failure disables this optional surface without poisoning audio.

### Host tests and diagnostics

`scripts/test-native.sh` includes the pure helper self-check, volume fixtures
and the Linux integration target (`cargo test --offline --locked --test dacp
-- --test-threads=1`). The latter compiles the production DACP module against a
fake catalog and publisher. Coverage includes exact v8 envelopes/BusyBox wget
bytes, all commands/no-ops, generation/instance/PID/UID fences, bounded framing,
fragmented/slow requests, cancellation, uncertain mutations without retries,
START transitions and fresh-session re-pinning, daemon outage recovery beyond
the old retry limit, 30 s exhaustion, child TERM/KILL/reap/PDEATHSIG, private
readiness, interface-scoped D-Bus message fields, auth-before-route status and
panic/whitelisted pin diagnostics. These checks do not establish device behavior.
Run `scripts/build-helper.sh` for the static MIPS artifact and SHA256SUMS.

Failure/unwind boundaries emit bounded JSON lines on **helper stderr**:
`event:disc_dacp_v1`, `phase:pin|publish|request|forward|worker`, static result,
numeric code. Pin waiting/ready/refusal includes `playback_phase`, `generation`
and busy/load/failure flags; unknown phases are replaced with `unknown`.
Requests, replies, panic payloads and account data are never logged.
`publish/spawned` code is the HTTP port, `publish/established` code is the wlan0
interface index, and `publish/exited` is raw Linux wait status (exit 7 = 1792).
`spawned` alone does not prove registration. Child publisher diagnostics also
inherit helper stderr. Worker failure remains independent of audio.

### Coordinator device test sequence

No device was accessed during implementation. Run these in a coordinator-owned
qualification window; keep tracing separate from final audio/timing acceptance.

1. Install the helper by the usual procedure and compare its SHA256. Enable
   managed audio/queue. Native **discards helper stderr**; native.log cannot show
   these diagnostics. Attach to the persistent helper **before selecting**:

   ```sh
   HELPER_PID=REPLACE_WITH_HELPER_PID
   strace -f -p "$HELPER_PID" -e trace=write,exit_group,execve,wait4 -s 300 -o /tmp/dacp.strace &
   TRACE_PID=$!
   ```

   Inspect complete `write(2,...)`/resumed writes, reassembling fragmented JSON.
   Keep the capture time bounded and stop with `kill -INT "$TRACE_PID"`; copy it
   off and remove `/tmp/dacp.strace` after collection. No persistent file logger
   is added: strace captures stderr despite native's discard and has an explicit
   operator-controlled lifetime. The tracing file itself is not size-capped.
   Capture mq_player's existing Avahi state logs and daemon PID/age alongside it
   to distinguish COLLISION, watchdog expiry and the initialization race.
2. Select a multi-track queue. Expect `pin/waiting` with status fields, then
   `pin/ready` within 15 s (or cancellation), `publish/spawned`, and
   `publish/established`. `avahi-browse -rpt _dacp._tcp` must show this service
   on **wlan0 IPv4 only**, with no lo entry; `netstat -lntp` must show
   `127.0.0.1:PORT`, no LAN listener. `ps` shows `disc-audio --dacp-publish PORT`.
   Observe daemon PID/age for at least two minutes before and after requests.
3. On the same observed port, use BusyBox wget with captured headers/status:

   ```sh
   PORT=REPLACE_WITH_CURRENT_PORT
   wget -q -S -O - --header="Active-Remote: 1986535575" "http://127.0.0.1:$PORT/ctrl-int/1/nextitem" >/tmp/dacp-body 2>/tmp/dacp-headers
   RC=$?
   cat /tmp/dacp-headers
   echo "wget_exit=$RC"
   ```

   First send a wrong token on **both** a supported and unsupported suffix:
   expect HTTP/diagnostic 403. Correct token + unknown suffix -> 404. Then the
   authenticated command must still work (204, wget exit 0); refusals must not
   close the listener. Rediscover after Next/Pause, which can tear down RTSP.
   Exercise previous/playpause/pause/play/stop where the session remains active.
   Compare native admission, generation transition and audible completion.
4. Select repeatedly, including immediately after Pause/Next and after a fresh
   selection in the **same helper PID**. Each START must pin its current native
   generation and publish a fresh session; old-generation keys must be refused.
   In a separate recovery run, terminate only the publisher child: expect a new
   child on the same port. In an explicitly controlled daemon-restart run,
   allow several seconds of daemon downtime: listener/audio must survive and
   publication must re-establish within the 30 s outage budget. Never interpret
   respawn alone as mDNS success. A longer outage withdraws this optional surface;
   the next START gets a new worker/budget. Stop during pin/backoff must promptly
   cancel, reap and withdraw. Check helper SIGKILL cleanup separately.
5. Exercise physical transport keys one at a time, comparing UI/native/audio
   evidence with deterministic GETs. If GET works but a key does not, capture
   loopback HTTP to distinguish no emission from refusal. Test rim/volume by ear
   separately. Retest >30 s playback without tracing and check the receiver's
   keepalive-fixed CPU baseline. On stop/pause, verify child/port/service removal;
   resume/next selection must create a fresh service.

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

## PCM request handling on the DISC

The helper reuses one 4,096-byte buffer on the serving thread's stack per
stream. Each DSCP request borrows only the validated payload length. The
first read stops at the header boundary, even when more data is queued.
Receiving one byte starts the 750 ms request budget. A partial header and
body share that deadline. The existing longer START handshake still runs
only after validation. ACKs use a nonblocking send and wait for socket
space only on backpressure.

The Linux bridge tests cover split and adjacent requests, stale bytes after
a short read, the first-byte deadline, receiver refusal, cancellation and
a full ACK socket. Run them from the helper directory in the Linux builder
with `cargo test --offline --locked --test bridge performance_tests`.

In a temporary MIPS32r2 release probe under QEMU, a local socket pair
alternated 4,096-byte and 1,408-byte DATA blocks with an idle synthetic
receiver. The probe checked every body and ACK and included the control
poll before each ACK. The following measurements compare the first revision
(`a623a50`) with the previous helper. For 4,000 exchanges the Rust allocation count fell
from 4,000 at `65d75ac` to zero, saving 11,008,000 cumulative bytes.
A separate trace across 60 exchanges counted 301 polls before and 181
after, including process setup. The probe ran with one CPU and 128 MiB.

Six pairs of processes alternated which build ran first. Each discarded
one warmup batch and timed five batches of 4,000 exchanges. Median time
fell from 83.6 ms to 52.3 ms. The slowest batches took 148 ms and 213 ms
respectively, so this run does not establish lower worst-case latency.
The probe excludes decoding, packetization, encryption, network delivery
and the physical receiver. Check audible playback and packet spacing on
a DISC before drawing conclusions about skips.

Three further runs timed individual exchanges with 88 MiB reserved and
the probe pinned to one CPU. Each ran 120,000 exchanges per build both
alone and sharing that CPU with a busy process. Without the competitor
neither build exceeded 8 ms. With the competitor the 99th percentile
fell in all three comparisons, from 45–75 µs to 22–39 µs. Counts over
8 ms were 13, 4 and 18 before, and 5, 3 and 28 after. The largest
observed delays were 14.9 ms before and 156.1 ms after. These are
local request timings under emulation, not audio underrun counts.

A separate probe sampled elapsed time and per-thread CPU time around
each exchange under the same contention. Two runs of 240,000 exchanges
per build gave median CPU times of 18.8–18.9 µs before and 14.0 µs
after. The slowest new exchange in this probe used 2.49 ms of CPU
over 8.13 ms elapsed. The 156 ms outlier did not recur and its cause
remains unknown.

Sharing the read and write error checks then avoided 64 KiB of MIPS
segment padding. Both the baseline and the final helper occupy 3,375,616
bytes. Repeating the 30-batch comparison with the shared checks gave
median times of 78.6 ms before and 54.5 ms after. The allocation and
poll counts were unchanged from the first revision.
