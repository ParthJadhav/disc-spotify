# Receiver spin: issues #28 and #8

2026-10-16; offline analysis. No device access or firmware execution. Baseline: `0103a81`. Stock `mq_player` SHA256 `a5a6740435758bb3f3d008a4306c93a463c6634318957bbf32086bd7b00fabbc`; `libshairplay.so.0.0.0` SHA256 `3de2b51d21c5c695bee7361790e0366e6b52a3704da647ad9f21ef195a7c399a`. Addresses below are ELF virtual addresses, obtained using MIPS objdump, Capstone and `.pdr` boundaries.

## 1. Loop and confidence

**High: concrete firmware defect; medium: explains measured CPU.** Embedded `mq_player` procedure `0x611860` names itself `rtsp_conversation` (`0x611898`, prctl). It initializes stack timeval `+0x510/+0x514` once to `{3,0}`. Its loop is:

```c
// 0x6118e8–0x611960; idle-path reconstruction
while (!please_shutdown /* 0x89b91c */) {
    FD_ZERO(&fds); FD_SET(conn->fd, &fds);
    if (select(conn->fd+1, &fds, NULL, NULL, &tv) == 0)
        continue; // timeval NOT restored
    /* read, dispatch, reply */
}
```

Instruction anchors: `0x61194c=0x0c209ee0` (select call), `0x61195c=0x1040ffe3` (zero-result backedge). Linux consumes timeval. Once exhausted, this polls TCP readability with zero timeout indefinitely. `OPTIONS` (`0x611600`) sets `conn+0x160=1`; reply cleanup `0x612880–0x6128a4` consumes that flag and restores `{15,0}` from `0x8b1ed8` (initialized at `0x60dc7c/0x60dc94`). RECORD/GET_PARAMETER share the ACK-only handler `0x610610`.

**This includes syscalls:** stock libc `select+0x34/+0x8c` loads syscall 4142 and calls `__mips_syscall5`. `/proc/.../syscall=running` snapshots cannot establish zero syscalls. No live PC/trace identifies the observed hot loop conclusively; a genuinely syscall-free spin would require further localization.

The `1.1.2-23-gd65b8e8` string is not an exact upstream-version identification: [d65b8e8 rtsp.c:257–329,781–827](https://github.com/mikebrady/shairport-sync/blob/d65b8e86e3048181d7c002bada4d879ee49f3f84/rtsp.c#L257) blocks in read; [3.1.7:455–484](https://github.com/mikebrady/shairport-sync/blob/38f977f1fbce9766b05f81dfb46c7392f5b87310/rtsp.c#L455) uses indefinite pselect. Stock is a modified hybrid, not either exact revision.

## 2. Sender dependence

**High:** helper `control.rs:420` already supplies DACP-ID/Active-Remote; `432–494` consumes complete replies. TCP remains open until teardown. It sends RECORD Range/RTP-Info and volume; neither resets this timer. No evidence ties latency/Connection headers, FLUSH, SSL buffering or missing DACP discovery to this loop. Any sender leaving RTSP quiet beyond 15 seconds should expose it; real-iPhone behavior remains untested. Ordinary requests/metadata alone do not necessarily reset it.

## 3. Ranked recommendations and verification

1. **Medium-high:** serialize `OPTIONS *` every five seconds through existing exchange/CSeq validation, including Session; maintain cancellation/deadlines and PCM pacing. No concurrent RTSP reader. This specifically rearms the timer.
2. **Low standalone:** one extra OPTIONS merely postpones recurrence; GET_PARAMETER heartbeat does not rearm. FLUSH interrupts audio; TCP half-close terminates ownership. No second credible header-only fix found.

Future device test: baseline/candidate/baseline, identical 60-second PCM; sample per-thread stat fields14/15, calculate `100*delta_ticks/(CLK_TCK*elapsed)`, plus context switches, underruns and Stop/local restoration. Briefly trace select/read or sample PC to resolve the syscall discrepancy. Test iPhone separately. Container-only scaled Linux reproduction: first wait21,685µs, then100,000 exhausted-timeval polls27,939µs; resetting restored28,901µs blocking. This validates semantics, not device causality.

Direct ALSA needs proven stock PCM release/restore, format/clocks/periods and coordinated DAC gain/mute ownership. Prior `stock-audio-route.md`, `kernel-audio-route.md`, `player-audio-handoff.md`, and `direct-audio-route/RESEARCH.md` establish no external lease: pause may retain PCM; closing `/dev/cs43131` mutes/powers down both chips. Merely opening hw:0,3 is insufficient.

## 4. DACP / UI-8

**High static; physical keys unverified:** internal AirPlay mode6 transport calls `0x610230/0x6102e8/0x61039c/0x610448` for play/pause/nextitem/previtem (calls at `0x42a5b4/0x42a4c8/0x42a698/0x42a6a8`). Not proof of literal playpause/stop requests. `0x60e7e8` formats HTTP GET `/ctrl-int/1/%s` plus Active-Remote; Avahi browser `0x6166e8` uses `_dacp._tcp`, resolver `0x615d54` extracts `iTunes_Ctrl_` ID. Compare [upstream discovery:96–104,392](https://github.com/mikebrady/shairport-sync/blob/86174aa27ebe7b098a86b0b85d32367e4feaf304/mdns_avahi.c#L96) and [HTTP:242](https://github.com/mikebrady/shairport-sync/blob/86174aa27ebe7b098a86b0b85d32367e4feaf304/dacp.c#L242).

Helper needs matching Avahi publication, reachable HTTP listener, token validation, bounded responses, and generation-fenced native controls. Test discovery and each physical key; teardown-on-pause needs explicit resume/lifetime handling.
