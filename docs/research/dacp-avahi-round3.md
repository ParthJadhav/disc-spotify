# DACP round 3: Avahi restart mechanism and bounded recovery

2026-10-16. Static analysis only; no device access. Base `6f33053` includes
round 2 `7cf199e`. Coordinator supplied device observations apply to helper
`92b337d8`, native `717b286e`; they are not candidate qualification.

## Inputs and reconstruction

Read the extracted stock rootfs under
`/Users/parthjadhav/Documents/Research/snowsky-disc-2026-10-07/stock-rootfs`.
No stock executable was run. MIPS32 little-endian Capstone disassembly, ELF
sections/dynamic symbols and string offsets give these anchors:

- `usr/bin/mq_player` SHA256
  `a5a6740435758bb3f3d008a4306c93a463c6634318957bbf32086bd7b00fabbc`.
- `usr/lib/libshairplay.so.0.0.0` SHA256
  `3de2b51d21c5c695bee7361790e0366e6b52a3704da647ad9f21ef195a7c399a`.
- Stock `etc/avahi/avahi-daemon.conf`: IPv4/IPv6 enabled; no active interface
  allow/deny restriction; default host/address publishing. No configured alias
  in `etc/avahi/hosts`. `etc/init.d/S50avahi-daemon` checks/starts with `-c || -D`,
  stops with `-c && -k`, reloads with `-r`. It has no watchdog/restart loop.
- Stock `avahi-publish` embedded getopt `hVsavRd:H:f` has **no interface or
  protocol option**. `-f` waits for a daemon but cannot exclude `lo` or IPv6.
  Changing `-H` alone does not provide an address for a different host.

## What actually invokes the daemon restart

`mq_player` Avahi initialization at `0x616264` constructs its client using
`avahi_client_new` (PLT `0x8278f0`) at `0x6162c4`, with flags 2 (`NO_FAIL`) and
callback `0x616c08`. After the constructor returns, `0x6162e0` unconditionally
clears `0x89b958`, its client-running flag. Callback RUNNING (state 2) sets this
flag to 1 at `0x616c4c`; REGISTERING, COLLISION, FAILURE and CONNECTING clear it.

The constructor can invoke the callback synchronously, as documented by the
[Avahi 0.8 client API](https://github.com/avahi/avahi/blob/v0.8/avahi-client/client.h#L53-L60).
Consequently, a synchronous RUNNING notification can be overwritten by
initialization. This is a concrete **conditional startup defect**, independent
of the helper's HTTP handler. Static evidence does not show which client-state
notification actually occurred in the supplied device session.

Initialization creates a 5,000 ms timer (`0x616308..0x616338`), callback
`0x616550`. When the flag is true, it clears the missing-running/restart counters.
When false for two ticks, `0x6165cc..0x616640` invokes `system` (PLT `0x8278c0`)
with the string at `0x813f00`:

```sh
killall -9 avahi-daemon 2>/dev/null; rm -f /run/avahi-daemon/pid; sleep 1; avahi-daemon -D
```

It permits five such restarts, then gives up. **The COLLISION callback is a
separate path:** state 3 branches at `0x616c28` to `0x616e20`; its log says
"restart daemon", but its direct `system` argument at `0x616e88..0x616e90` is
only `avahi-daemon -D` (`0x814220`). It frees/recreates its own client and sleeps
200 ms, with six attempts before its own give-up path. The killing command is
in the timer path, not that COLLISION branch.

Confidence: high in these static mechanisms; medium that the watchdog explains
the supplied new daemon PID; **unproven trigger**. The coordinator observed
publication followed by daemon death, and >2 minutes stability without
publication. That correlation does not identify a host/address collision,
resolver failure, client startup race, or an HTTP-triggered state change.
Capture mq_player's own state logs/execs next to helper diagnostics to decide.

## Candidate explanations and mitigation

- The DACP browser (`0x6167b0..0x6167bc`) uses unspecified interface/protocol.
  Resolver creation (`0x615c88..0x615cc0`) preserves the browse interface and
  protocol. Resolver FOUND (`0x615de4..0x615e68`) matches the ID and forwards
  only ID + port to `0x60fb08`; the resolved IP is not passed to HTTP.
  A loopback A record therefore cannot directly redirect HTTP elsewhere.
- HTTP uses the saved RTSP peer address (`0x60f984..0x60f9ac`,
  `0x60e84c..0x60ea68`). Discovery is still needed to learn the ephemeral port;
  the RTSP DACP-ID alone supplies no port. No supported publication-free path
  was found. There is no restart call in these resolver/HTTP procedures.
- `libshairplay` `dnssd_init` (`0x2560..0x273c`) dynamically loads
  `libdns_sd.so` and DNSServiceRegister/RefDeallocate/TXTRecord functions
  (strings at `0x13f64..0x13ff0`). RAOP registration (`0x279c..0x2be4`)
  supplies interface 0/default host. No Avahi-client/watchdog import or matching
  watchdog string was found in this library. The traced watchdog is the
  embedded receiver in mq_player, not libshairplay's registration wrapper.
  Following the loaded library resolves `libdns_sd.so` to the stock
  `libdns_sd.so.1.0.0` (SHA256
  `50f601a96b4bdd77ea302437b78f1381a3cc27b5c06b5dca3c78387bd89f03d5`).
  It imports `libavahi-client.so.3`/Avahi entry-group APIs and identifies itself
  as Avahi's Bonjour compatibility layer. This registration route therefore
  uses the same Avahi daemon, not an independently embedded Bonjour stack.
- A service-group collision and a global host-record collision are distinct
  [Avahi states](https://github.com/avahi/avahi/blob/v0.8/avahi-common/defs.h#L213-L228).
  A normal additional D-Bus client/service does not by itself establish a global
  host collision. `lo` plus a shared hostname is a hypothesis, not a finding.

Round 3 removes the observed multi-interface publication using Avahi's
[EntryGroup D-Bus API](https://github.com/avahi/avahi/blob/v0.8/avahi-daemon/org.freedesktop.Avahi.EntryGroup.xml#L45-L55):
interface `if_nametoindex("wlan0")`, protocol `INET` (0), domain `local`, normal
host (empty string), no added address/host records. This is a **candidate
mitigation**, not proof the watchdog trigger is fixed. No daemon config, stock
binary, service name/ID or RTSP peer is changed. The helper includes pinned
`dbus` 0.9.9 and vendored `libdbus-sys` 0.2.7 because stock avahi-publish cannot
express the needed restriction; no stock shared library is loaded into musl.

A dedicated `disc-audio --dacp-publish PORT` child owns the connection/group;
termination/disconnection withdraws it. D-Bus calls pin the unique daemon owner,
so replacement owners cannot reuse a stale group path. EntryGroup establishment
emits one byte on a private pipe; process existence alone is not readiness.
The parent retains the HTTP port and pinned native generation during recovery,
with 250 ms exponential backoff capped at 2 s and a 30 s outage deadline. A live
but stalled child also times out. Each healthy establishment resets that outage
budget; repeated later outages get their own bounded recovery. Parent death and
session teardown still terminate/reap the child. No daemon restart is initiated
by the helper.

Pinning has a separate 15 s overall deadline, 400 ms attempt deadlines, the same
bounded backoff, and cancellation polling at 10 ms. It waits through all status
phases/flags until settled playing/paused with a nonzero generation, preserving
the first native instance ID. A fresh worker per START pins afresh, including
later STARTs in the resident helper. Commands never re-pin. Pin diagnostics
include whitelisted playback phase, generation and pending/busy/failure flags.

The wrong-token/404 ambiguity was parser precedence: unsupported routes returned
404 before inspecting Active-Remote. Authentication now precedes route lookup:
wrong/missing token -> 403 for supported and unsupported routes; authenticated
unknown route -> 404. Malformed HTTP remains 400.

## Host validation

An isolated Linux container (`--network none`, dummy multicast-capable `wlan0`
with test address `192.0.2.2`, private system D-Bus and Avahi daemon) ran the
actual Linux helper `--dacp-publish 36514`. Browsing observed only wlan0/IPv4,
with the expected ID and port, and no loopback/IPv6 entry. Stopping Avahi made
the child fail; a replacement daemon accepted a fresh child on the same port.
Terminating that child removed the service after goodbye/cache propagation.
This validates real D-Bus signatures, group lifecycle, unique-owner loss and
publication scoping against host Avahi. It does not execute stock mq_player,
prove the device's daemon-kill trigger, or qualify physical keys. The test
script, container recipe and result are retained under ignored
`build/publication-check/` in the implementation worktree.

The Linux fixtures additionally test parent-side bounded backoff, readiness,
30 s outage exhaustion, port/pin retention, START transitions/new sessions,
authentication precedence and diagnostics. The full `scripts/test-native.sh`
gate and `scripts/build-helper.sh` provide native/helper regression and static
MIPS build evidence separately from these host Avahi observations.
