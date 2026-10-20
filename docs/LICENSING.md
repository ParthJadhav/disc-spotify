# Licensing, trademarks and commercial-sale analysis

**Product decision, 20 October 2026:** free, open-source distribution with optional
donations. The paid-client and paid-Pro-pack alternatives below are historical
research, not the implementation plan. See [SUPPORT.md](SUPPORT.md). This decision
does not itself change component licenses or third-party service permissions.

> **NOT LEGAL ADVICE.** This is an engineering research memo written on 19 October 2026 to prepare for a
> conversation with a lawyer. It summarises licence texts, public policies and the repository as it stands. It is
> not a legal opinion. Laws differ by country (US, EU/UK and India are all plausible here). Spotify's terms change
> often. Verify every point with qualified counsel before selling anything.

Scope: commercial distribution of the product built from this repository. That product is the GPL UI (`ui/`), the
Rust player service (`native/`), the audio helper (`helper/`), the firmware recipe/init/updater (`firmware/`) and
the portable installer (`installer/`, which vendors the diskOS installer). The user's own FiiO V2.57 zip is
combined with these **on the user's computer**.

---

## 1. Summary table

| Component | Where | Licence (as found) | Copyleft reach | Can it be proprietary? | Main obligations when selling |
|---|---|---|---|---|---|
| diskOS UI fork (`mq_ui`), incl. our Spotify screens | `ui/` | **GPL-3.0-or-later** (`ui/COPYING`; © diskOS contributors + our changes) | Strong: whole `mq_ui` binary | **No.** Our UI changes are a derivative of GPL code and must stay GPL-3.0+. | Ship or offer Corresponding Source (incl. build scripts) to every buyer. Keep notices. No extra restrictions: buyers may redistribute, even for free. |
| `diskos-artdec`, `diskos-bootprobe` | `ui/tools/`, upstream payload | GPL-3.0-or-later | Strong | No | Same as UI |
| LVGL 9.2 (+ TJpgDec, qrcodegen inside LVGL) | `ui/lvgl/` | MIT; TJpgDec BSD-style (ChaN); qrcodegen MIT | None | n/a (inside GPL UI) | Keep copyright/licence texts |
| SQLite, md5, jsmn, stb_image, musl | `ui/` | Public domain / public domain / MIT / MIT-or-PD / MIT | None | n/a | Keep notices (jsmn, musl, stb) |
| Fonts (Montserrat, Source Han Sans, IBM Plex, Doto, Inter, DSEG, JetBrains Mono, Space Grotesk, Nunito, Courier Prime, Rubik Glitch, Noto Sans) | `ui/font_*.c`, `ui/licenses/` | **SIL OFL-1.1** | Font-only | n/a | Include OFL text + copyright. Do not sell fonts by themselves. Do not use Reserved Font Names ("Plex", "DSEG", ...) for modified/subset versions (diskOS already renamed them). |
| Font Awesome Free glyphs (LVGL symbols) | `ui/font_icons_*.c`, LVGL | OFL-1.1 (font) + **CC-BY-4.0** (icons) | None | n/a | Attribution required. `ui/licenses/CC-BY-4.0.txt` and Font Awesome attribution now accompany the OFL font notices. |
| Spotify logo (formerly `ui/spotify_brand_icon.h`), Spotify Green styling | `ui/spotify/` | **Spotify trademark/copyright. Not ours to license.** | n/a | n/a | **Logo removed (Oct 2026)**: replaced by an original Riffnook mark drawn from LVGL primitives (`ui/spotify/build.c`, `product_mark`). The accent green #1ED760 remains as a colour (section 3.6). |
| Native player service `disc-resident-service`, `disc-trust` | `native/service`, `native/third_party/disc-trust` | MIT (sole author: Parth Jadhav, per git history) | None | **Yes**, for future versions. Copyright holder can relicense. No copyleft dependency forces it open (scan below). | Keep MIT/Apache/Unicode/BSD/Zlib notices. Publish source of MPL-2.0 files. |
| librespot 0.8.0 (audio, core, metadata, oauth, playback, protocol), patched | `native/third_party/librespot` | **MIT** | None | Yes (modifications may be closed) | Keep MIT notice. Legal risk here is Spotify's, not the licence's (section 3). |
| Symphonia 0.5.5 (incl. our patched `symphonia-format-ogg`) | crates.io + `native/third_party/symphonia-format-ogg` | **MPL-2.0** | **File-level** only | Larger work yes. Modified MPL files must stay MPL. | Make source of the MPL files (incl. our Ogg patch) available. Tell recipients where. |
| `priority-queue` 2.7.0 | crates.io | LGPL-3.0-or-later **OR** MPL-2.0 | Choose MPL-2.0 | Yes | Elect MPL-2.0 in notices |
| OpenSSL 3.6.3 (via `openssl-src`, static) | native + helper | Apache-2.0 | None | Yes | Apache-2.0 text + NOTICE handling. Note export-control (crypto). |
| Mozilla CA bundle | `native/third_party/certs` | MPL-2.0 (data) | File-level | Yes | Keep file and its source/notice |
| Audio helper `disc-audio` (Rust + 6 C units) | `helper/` | **GPL-3.0-or-later (our own choice; sole author)** | Strong, but only because we chose it | **Could be relicensed** by its sole author for future versions. Already-published GPL copies stay GPL. | While GPL: source offer for buyers. |
| libdbus (vendored, static, inside helper) | `libdbus-sys` `vendored` feature | **AFL-2.1 OR GPL-2.0-or-later** | Choose one | If helper goes proprietary: elect AFL-2.1 (attribution, patent-termination). | Ship the dbus COPYING text |
| diskOS installer (Python), launcher, boot scripts, rm-guard | `firmware/image/upstream/` | MIT | None | n/a (keep MIT) | Keep LICENSE/NOTICE |
| diskOS host tools: usbboot, squashfs-tools (+ liblzo2, libusb, glibc static), SPL | release installer zips | GPL-2.0-or-later / LGPL-2.1 / GPL-2.0 | Strong, per binary | No (third-party) | Already handled by upstream: complete source + relink recipes must travel with **every** installer zip we sell. The SPL contains about 332 bytes of factory DDR parameters with unresolved provenance (upstream `SPL_SOURCE.md`). |
| Dropbear (`dropbearmulti`, Debug Mode only) | image | MIT-style | None | n/a | Licence text. Old version (2022.83, Terrapin): security, not licensing. |
| Our firmware recipe, init scripts, updater, packaging | `firmware/`, `installer/`, `scripts/` | MIT (repo default; most files have no header) | None | Yes | Add SPDX headers to be explicit |
| Linux 4.4.94 kernel, BusyBox, other stock GPL/LGPL userland | FiiO zip (built locally) | GPL-2.0 (kernel; BusyBox is GPL-2.0-only) | Strong | n/a | **We do not distribute them**, so no source obligation falls on us (FiiO owns that obligation). Becomes ours if we ever ship a built image or a pre-flashed device. |
| FiiO proprietary bits (mq_player, mq_ui stock, init scripts, ffmpeg build, Ingenic blobs, AirPlay receiver key) | FiiO zip | **Proprietary, all rights reserved** (no EULA found) | n/a | n/a | Never redistribute. Distribute only our patch logic. The installer decrypts FiiO's OTA (fixed key `fo123`): see section 4. |
| Python deps fetched by user's pip (pyusb, pycryptodome) | `installer/requirements.txt` | BSD-3 / BSD-2 + public domain | None | n/a | Not redistributed by us |
| **Spotify service/protocol, client ID, audio, metadata, lyrics** | runtime | **Spotify User Terms, User Guidelines, Developer Terms/Policy** | Contractual + trademark + anti-circumvention | n/a | **Highest risk.** Commercial sale of a streaming client is expressly prohibited (section 3). |

### Cargo licence scan (run 19 Oct 2026)

Method: `cargo metadata --locked --filter-platform mipsel-unknown-linux-musl` with an isolated `CARGO_HOME`, then a walk
of normal and build dependencies from the workspace members (dev-only dependencies excluded). These are SPDX
`license` fields from each crate's `Cargo.toml`.

**native/** (258 packages): MIT OR Apache-2.0 (and spellings of it) 152; MIT 58; Unicode-3.0 18 (ICU4X, `zerovec`,
`yoke`, ...); MPL-2.0 8 (Symphonia); Apache-2.0 only 3 (`openssl`, `sync_wrapper`, `nonzero_ext`); Unlicense OR MIT
3; Zlib 2 (`foldhash`, `zlib-rs`); BSD-3-Clause 1 (`subtle`); `encoding_rs` (Apache/MIT AND BSD-3); `ryu`
(Apache-2.0 OR BSL-1.0); `priority-queue` (**LGPL-3.0-or-later OR MPL-2.0**); plus a few triple-licensed
permissive crates.

- **No GPL or AGPL crate. No crate without a declared licence.** The only LGPL is in the dual-licensed
  `priority-queue`, where MPL-2.0 can be elected.
- Copyleft that remains is **file-level MPL-2.0** (Symphonia + our patched Ogg demuxer + CA bundle).
- Local path crates: `disc-resident-service` MIT, `disc-trust` MIT, six librespot crates MIT,
  `symphonia-format-ogg` MPL-2.0.

**helper/** (29 packages): mostly MIT OR Apache-2.0. `openssl` Apache-2.0. `disc-audio` itself
**GPL-3.0-or-later**. Cargo's metadata **misses** that the `libdbus-sys` `vendored` feature compiles libdbus C
source, which is **AFL-2.1 OR GPL-2.0-or-later** (`vendor/dbus/COPYING`).

Before every release, regenerate this with `cargo about` or `cargo deny check licenses` and produce a full notice
bundle. The `license` field is self-declared, and C code vendored by `-sys` crates is not reflected in it.

---

## 2. Per-component obligations

### 2.1 diskOS UI fork (GPL-3.0-or-later)

- **Source:** upstream `diskos/NOTICE.md` says the UI is GPL-3.0-or-later and kept "deliberately separate from the
  MIT tooling above so UI forks stay open". Upstream `LICENSE` (MIT) covers only the installer, scripts and docs.
  `diskos-disco` has the same split.
- **Our Spotify screens** (`ui/spotify/*.c`, `spotify_catalog.c`, `catalog_ipc.c`, `spotify_art.c`) are compiled
  into the same `mq_ui` binary. They are part of the GPL work. They cannot be closed or relicensed without
  permission from every diskOS contributor.
- **Selling is allowed.** The GPL permits charging any price for copies
  ([FSF FAQ #DoesTheGPLAllowMoney](https://www.gnu.org/licenses/gpl-faq.html#DoesTheGPLAllowMoney),
  [Selling Free Software](https://www.gnu.org/philosophy/selling.html)). Obligations under
  [GPLv3](https://www.gnu.org/licenses/gpl-3.0.html):
  - **§6 Corresponding Source** for the exact shipped binary. This includes "scripts used to control compilation
    and installation": `scripts/build-ui.sh`, `ui/Dockerfile`, the toolchain recipe and LVGL. Either ship it
    alongside the binary or offer it from the same place at no extra charge (§6(d)). A written offer (§6(b))
    also works but adds a three-year obligation.
  - **§4/§5:** keep copyright and licence notices. Mark our changes with a date.
  - **§10:** no further restrictions. Buyers may resell or give away the UI and its source. **A licence-key check
    inside the GPL UI is legal but unenforceable**, because anyone may remove it and redistribute the result.
  - **§3:** GPL code cannot be treated as an "effective technological measure". Anti-circumvention claims cannot
    be used to protect a key check inside GPL code.
  - **§6 "User Product" / Installation Information** (the anti-"tivoization" rule) applies when object code is
    conveyed in a transaction that transfers possession of a consumer device. **Selling software for a DISC the
    buyer already owns is arguably outside this rule. Selling pre-flashed DISCs would trigger it**: buyers must
    then be able to install modified UI builds. The documented mask-ROM full-flash path probably satisfies this
    even though the combined updater only accepts our signature. Document that path explicitly.
- **Spotify logo inside GPL source:** `ui/spotify_brand_icon.h` was generated from Spotify's brand SVG. We cannot
  license it under GPL. **Removed in October 2026** (with its generator, `tools/gen_brand_icon.py`). The UI now
  draws an original Riffnook mark (a ring, a groove and a spindle) from LVGL primitives. It is still in git
  history, so a public release should start from a fresh history or accept that the old blob stays reachable.

### 2.2 GPL UI talking to a non-GPL service over IPC

- The UI and `disc-resident-service` are **separate executables**. They are started separately by init scripts
  and exchange LF-delimited JSON over a Unix socket (`/usr/data/disc-spotify/catalog.sock`, contract in
  `native/CONTRACT-v8.md`). The UI also works without the service (the local player).
- The FSF says "pipes, sockets and command-line arguments are communication mechanisms normally used between two
  separate programs". It also warns that programs exchanging "complex internal data structures" with intimate
  semantics can be a single work ([FSF FAQ #MereAggregation](https://www.gnu.org/licenses/gpl-faq.html#MereAggregation)).
- **Assessment:** a versioned, documented, narrow JSON protocol, separate processes, and capability negotiation all
  strongly support "separate works". Keep it that way:
  - Never link UI code into the service, or the reverse.
  - Never share C headers or structs across the boundary.
  - Keep the protocol public and documented, so a third party could write either side.
  - Don't ship a GPL-only component that exists *only* as a plug-in to the proprietary one.
- The same reasoning applies to the **service ↔ helper** boundary (child process + socket/stdin).

### 2.3 LVGL, SQLite, jsmn, md5, stb_image, musl

- Permissive or public domain. Keep the licence texts in the source and in an on-device / About-screen notice.
- `ui/licenses/` now includes MIT-JSMN, MIT-musl, MIT-qrcodegen
  (`LV_USE_QRCODE 1`), LICENSE-TJpgDec (`LV_USE_TJPGD 1`) and CC-BY-4.0.
  `THIRD-PARTY.txt` binds them to the vendored headers/font-generation inputs.
  musl itself is fetched by the pinned toolchain; its full v1.2.6 COPYRIGHT
  (including individual credits and additional terms) is retained.

### 2.4 Fonts (OFL-1.1) and Font Awesome

- The [OFL-1.1](https://openfontlicense.org/open-font-license-official-text/) allows bundling, embedding and selling
  fonts *with* software. It forbids selling a font by itself. Modified or subset fonts must not use a Reserved
  Font Name (IBM Plex "Plex", DSEG "DSEG"). Converting a font to LVGL bitmaps is a modification
  ([OFL FAQ](https://openfontlicense.org/ofl-faq/)). diskOS's internal names (`diskos_mono`, `diskos_hifi_seg`)
  avoid the RFNs. Keep it that way in any UI text or marketing.
- Font Awesome Free icons are under CC-BY-4.0 and need attribution
  ([fontawesome.com/license/free](https://fontawesome.com/license/free)).

### 2.5 Native service and librespot (MIT, closable)

- [librespot](https://github.com/librespot-org/librespot/blob/dev/LICENSE) is MIT. Its modifications
  (`native/third_party/PATCHES.md`) may stay closed. Keep the MIT notice in binary distributions (licence screen /
  NOTICE file).
- **Symphonia** ([MPL-2.0](https://www.mozilla.org/en-US/MPL/2.0/FAQ/)) is file-level copyleft. The combined
  binary can be proprietary (a "Larger Work", §3.3). The *MPL files*, including our patched
  `symphonia-format-ogg`, must be available in source form, and recipients must be told how to get them (§3.2).
  The cheapest route is to publish `native/third_party/symphonia-format-ogg` publicly.
- `priority-queue`: elect MPL-2.0. Unicode-3.0, BSD-3, Zlib, BSL-1.0, Apache-2.0: include licence texts. Apache-2.0
  also requires reproducing any NOTICE files (OpenSSL 3 has none of significance, but check).
- **Relicensing:** the repository is currently private and MIT-licensed. Git history shows one author. As copyright
  holder, Parth can release *future* versions of `native/` under a proprietary licence. Any MIT copies already
  given out stay MIT.
- **Authorship caveat:** much of `native/` and `helper/` was written by AI agents (see `AGENTS.md`). The US
  Copyright Office takes the position that purely AI-generated material is not copyrightable without sufficient
  human authorship ([copyright.gov/ai](https://www.copyright.gov/ai/)). That can weaken the ability to enforce a
  proprietary licence (or the GPL) on those parts. See the lawyer questions.

### 2.6 Audio helper (GPL-3.0-or-later by choice)

- The helper's SPDX headers say GPL-3.0-or-later. `THIRD_PARTY.md` and `IMPORT.json` show its code was imported
  from the author's own research stages, not from third-party GPL projects. If that is confirmed (no
  shairport-sync, raop_play or diskOS code inside), it can be **relicensed** for future versions. Static libdbus
  then needs the **AFL-2.1** election, and OpenSSL stays Apache-2.0.
- If it stays GPL: ship source to buyers as for the UI. Under the GPL, AFL-2.1 libdbus must be taken under
  GPL-2.0-or-later. That combines with GPL-3.0-or-later.
- The embedded receiver public key is derived from FiiO's `mq_player`. Only public modulus and exponent are
  shipped. The 1675-byte region is PEM-private-key sized and is likely the widely published AirPort Express
  AirPlay-1 key. Shipping the public half is low risk. Never ship the private half. Interoperability reverse
  engineering is discussed in section 4.

### 2.7 Stock rootfs: Linux kernel, BusyBox, other GPL/LGPL, FiiO proprietary

- The installer **downloads FiiO's zip from FiiO** (or takes a local copy), decrypts and edits it **on the user's
  machine**, and flashes only the rootfs. We never distribute the kernel, BusyBox
  ([GPL-2.0-only](https://busybox.net/license.html)) or FiiO code. Their GPL source obligations stay with FiiO.
- The recipe *modifies* FiiO's `fiio_init.sh` and replaces `bin/rm` (a BusyBox link) with diskOS's MIT shell
  guard. We distribute the patch logic, not FiiO's file. Keep it that way: never commit or ship extracted FiiO
  files, test fixtures copied from the rootfs, or prebuilt images (already rules in `AGENTS.md` and `RELEASING.md`).
- If we ever ship an image or a pre-flashed device, we become a distributor of GPL kernel/BusyBox binaries. We would
  then owe their Corresponding Source, which FiiO has not (to our knowledge) published. That would block such a
  product.

### 2.8 diskOS installer and host tools

- MIT Python installer: keep LICENSE/NOTICE. Host tools are GPL/LGPL. Upstream already ships complete source and
  relink recipes, and our `installer/package_release.py` copies them. Every sold installer zip must carry the
  same source, or a link from the same place.
- The SPL's DDR parameter block has an unresolved provenance (captured from a FiiO/Ingenic factory configuration).
  Small register tables are likely non-copyrightable facts, but it is flagged as open upstream. Inherit the
  disclosure.

---

## 3. Spotify

### 3.1 What the current build does

- It uses librespot's private protocol (access points, `spclient`, audio keys) to decrypt Spotify's encrypted Ogg
  Vorbis streams on the device.
- It authenticates with the device-code flow at `spotify.com/pair` using client ID
  `65b708073fc0480ea92a077233ca87bd` (`native/service/src/persistence.rs`). This is the **Spotify desktop
  client's own ID**, which librespot uses as "keymaster". It is not a client ID registered to us.
- It fetches Spotify lyrics (licensed third-party content) from `spclient`.
- It shows the official Spotify icon and Spotify Green styling.
- ROADMAP N-7 plans a Spotify Connect target.

### 3.2 Spotify Developer Terms and Developer Policy

Sources: [Developer Terms v10, effective 15 May 2025](https://developer.spotify.com/terms) and
[Developer Policy, effective 15 May 2025](https://developer.spotify.com/policy).

- **We are not a licensed "SDA" at all.** The Developer Terms license only the documented "Spotify Platform" (§II.12,
  §III.1). The licence is for "private personal use" (§III.1.a) and only on "Approved Devices": desktops, laptops,
  tablets, mobiles "and such other devices that we approve in writing" (§II.1). A DISC is not an approved device.
  Reverse-engineering the Spotify Platform is prohibited (§IV.2.1.b).
- **Commercial use is prohibited for streaming apps.** Developer Policy §IV.2: "commercial uses are not permitted
  for SDAs". Examples given: "the sale, whether integrated or as a standalone product, of a Streaming SDA" (IV.2.1),
  "any e-commerce (e.g., in-app payment or monetization) initiated via a Streaming SDA" (IV.2.2), and ads or
  sponsorships (IV.2.3). **This alone rules out selling the app or a licence key** under Spotify's developer
  framework. Being unregistered doesn't help: it removes even the personal-use licence.
- **"Do not create a product that competes with Spotify":** the current wording is Policy §III.11: "Do not build
  products or services that mimic, or replicate or attempt to replace a core user experience of Spotify" without
  written permission. A full library/search/playback client is exactly that.
- **Other Policy items that bite:** §IV.1 (streaming only for Premium subscribers; we already require Premium),
  §III.3 (no voice control), §III.5 (no integration with other services' streams; mixing with the local player is
  probably fine, but don't blend sources), §III.10 (no public or business playback).
- **Web API is not a way out.** Extended quota needs a registered organisation with "at least 250k MAUs"
  ([quota modes](https://developer.spotify.com/documentation/web-api/concepts/quota-modes),
  [April 2025 criteria](https://developer.spotify.com/blog/2025-04-15-updating-the-criteria-for-web-api-extended-access)).
  Development mode is capped at five allow-listed users and needs Premium
  ([Feb 2026 update](https://developer.spotify.com/blog/2026-02-06-update-on-developer-access-and-platform-security)).
  The Web API also cannot stream audio to a MIPS device.

### 3.3 Spotify user terms

- [Terms of Use (updated 4 Sep 2026)](https://www.spotify.com/us/legal/end-user-agreement/): "personal,
  non-commercial use"; users "will not redistribute, sell or transfer the Spotify Service or the Content"; no use
  "in any manner not expressly permitted"; no rights to Spotify Brand Features.
- [User Guidelines](https://www.spotify.com/us/legal/user-guidelines/) prohibit "reverse-engineering, decompiling,
  disassembling, modifying, or creating derivative works", "circumventing any technology used by Spotify, its
  licensors, or any third party", and "selling, renting, sublicensing, leasing or other monetization except as
  expressly permitted".
- **Every buyer would be breaching Spotify's terms by using the product. We would be selling a tool whose only
  purpose is to do so.** The consequences fall partly on users (account suspension) and partly on us: inducement
  or tortious interference, trademark claims, and DMCA §1201 trafficking claims (section 3.5).

### 3.4 Status of librespot-based clients (October 2026)

- **Tolerated, not authorised.** Spotify has never licensed librespot. Free, open-source projects built on it
  (raspotify, spotifyd, Music Assistant, Volumio's old plugin) have operated for years without known lawsuits. None
  of them is a paid product as far as we could find.
- **Spotify enforces against circumvention tools on GitHub.** Examples: DMCA notices against "re-unplayplay"
  forks (Feb 2025, [GitHub DMCA mirror](https://git.randommeaninglesscharacters.com/github/dmca/commit/61ef99d4a55856b733099c39eacf6c5aaf667e9b)),
  SpotifyDL ([TorrentFreak](https://torrentfreak.com/?p=266758)), EeveeSpotify (Aug 2025,
  [Digital Music News](https://www.digitalmusicnews.com/?p=327432)), and XSpotify (2021, anti-circumvention claim,
  [Tecnoblog](https://tecnoblog.net/noticias/spotify-exige-remocao-programa-baixa-musicas-streaming/)). librespot
  maintainers report "the occasional demand or threat" and have declined to implement lossless or PlayPlay
  ([librespot#1583](https://github.com/librespot-org/librespot/issues/1583),
  [#1649](https://github.com/librespot-org/librespot/issues/1649)).
- **Technical decay. This is also a product-liability problem.** Since about December 2025, **new Spotify accounts
  get "audio key error" and cannot play through librespot at all**. Older accounts work but see bursts of
  key-rate-limit errors. This was still open in October 2026
  ([librespot#1649](https://github.com/librespot-org/librespot/issues/1649), 155 comments). Token-auth paths broke
  on 10 Aug 2026 ([#1737](https://github.com/librespot-org/librespot/issues/1737)). A paid product would fail
  outright for a growing share of buyers. That invites refunds, chargebacks and consumer-law conformity claims
  (EU [Digital Content Directive 2019/770](https://eur-lex.europa.eu/eli/dir/2019/770/oj)).
- **Official alternative: Spotify Soloist** (13 Aug 2026,
  [blog](https://developer.spotify.com/blog/2026-08-13-introducing-spotify-soloist),
  [docs](https://developer.spotify.com/documentation/soloist)). It is a headless Spotify Connect client for Linux
  with a local WebSocket API and lossless audio. It does not fit this product today:
  - It ships only for aarch64, armv7l and x86_64. **There is no MIPS build**
    ([downloads](https://developer.spotify.com/documentation/soloist/reference/downloads-and-updates)).
  - "Do not redistribute Spotify Soloist archives or binaries directly."
  - Builds expire after 90 days.
  - Each user must create their own API key from a Premium account and must not embed it
    ([auth](https://developer.spotify.com/documentation/soloist/concepts/authentication)).
  - Use is under Spotify's user Terms.

  It is still worth asking Spotify whether a MIPS32r2/musl build is possible. If one existed, a user-supplied
  key and Soloist download would be the only Spotify-sanctioned architecture for a free product.
- **Spotify Connect / eSDK partner program**
  ([Commercial Hardware](https://developer.spotify.com/documentation/commercial-hardware)): "available only for
  approved partners". Applications are accepted only from organisations, not individuals. It involves an NDA,
  eSDK agreement, Certomato certification, two test devices and a distribution agreement. It is designed for the
  **hardware maker**, so FiiO is the natural applicant, not a third-party firmware seller. N-7 (a librespot
  Connect target) would also use the protected "Spotify Connect" mark and feature without certification. Don't
  ship it commercially.

### 3.5 Anti-circumvention exposure (Spotify side)

- librespot fetches per-track AES keys and decrypts protected sound recordings with a client that impersonates
  Spotify's desktop app. Spotify has argued in DMCA notices that such tools circumvent its access controls.
  [17 U.S.C. §1201](https://www.law.cornell.edu/uscode/text/17/1201) prohibits circumvention (a)(1) and
  *trafficking* in circumvention tools (a)(2)/(b), whether sold or free. **Selling the tool is the aggravating
  fact.** EU equivalent: [InfoSoc Directive 2001/29/EC Art. 6](https://eur-lex.europa.eu/eli/dir/2001/29/oj).
- Counter-arguments for counsel: the user is a paying Premium subscriber with authority to hear the works. No
  persistent copy is made. Some circuits require a nexus to infringement (*Chamberlain v. Skylink*, Fed. Cir.
  2004), though *MDY v. Blizzard* (9th Cir. 2010) does not.
- **Frank risk assessment:** commercial sale of this Spotify client is **high risk**. The most likely outcomes, in
  order:
  1. Spotify blocks the client ID or accounts, or playback simply keeps failing (already happening for new accounts).
  2. A DMCA takedown of the repo and release pages, and payment-processor or storefront removal.
  3. A cease-and-desist letter citing trademark, ToS inducement and §1201.
  4. Less likely but possible: a lawsuit seeking damages or profits, which a paid product makes easier to justify.

  Donationware with no in-app payments resembles the tolerated librespot ecosystem but is still not authorised.

### 3.6 Branding and naming

Source: [Spotify Design & Branding Guidelines](https://developer.spotify.com/documentation/design).

- "The app name should not include 'Spotify' or be similar to 'Spotify' in sound or spelling." "It shouldn't imply
  endorsement by Spotify, but suggesting to users that it is 'for Spotify' is acceptable."
- "Don't incorporate Spotify's trademarks, in whole or in part, in the name of your company, product, application".
  Developer Terms §IV.2.3.b and §VII.1.c add: no Spotify Marks in a company or service name, and no domain or
  trademark containing "Spotify".
- Logo rules: no modification and no recolouring outside the specified variants ("there are no exceptions"). The
  green logo goes only on black or white backgrounds, at a minimum of 21 px for the icon. Logo use is a licence
  granted to registered SDAs "solely to promote" them (§III.1.c). **An unofficial client has no logo licence.** Our
  UI recolours an A8 mask of the icon. That is fine visually, but there is still no licence.
- "Works with Spotify" and "Made with Spotify" are not offered phrases. "Works with" reads like a certification
  badge, so avoid it.
- **Therefore:**
  - **"DISC Spotify" must be renamed before any public release, paid or free.** So must the repo name, domain and
    any store listing.
  - Plain-text referential use is the defensible ground: nominative fair use (US, *New Kids on the Block v. News
    America*, 9th Cir. 1992) and EU Trade Mark Regulation
    [2017/1001 Art. 14(1)](https://eur-lex.europa.eu/eli/reg/2017/1001/oj). An example: "Unofficial player for
    Spotify Premium accounts. Not affiliated with, endorsed or sponsored by Spotify AB."
  - Remove the Spotify logo from the UI, icons, marketing and the GPL source. Use a neutral music-note glyph and a
    text label. Avoid making Spotify Green plus black the product's own trade dress.
- **Update (20 Oct 2026):** the owner chose **Riffnook**, replacing SpotiDisc. Current UI/installer branding and
  public documentation use Riffnook; internal paths and compatibility identifiers stay unchanged. The earlier
  SpotiDisc-specific naming concern below is historical. This rename does not constitute trademark clearance.
- **Status (19 Oct 2026):** the owner chose the name **SpotiDisc**. The logo is gone and the disclaimer
  "SpotiDisc is an unofficial client for the SNOWSKY DISC. Requires Spotify Premium. Not affiliated with or endorsed
  by Spotify or FiiO." is in the README, the installer output and the UI's Settings > About.
  - **Open risk:** "SpotiDisc" begins with "Spot" and contains "Spoti". The guidelines quoted above ("should not
    include 'Spotify' or be similar to 'Spotify' in sound or spelling") and the "avoid Spoti-" advice below both
    cut against it. Get a trademark opinion before any public release.
  - The name is defined once per language: `ui/product.h` (`PRODUCT_NAME`, `PRODUCT_DISCLAIMER`) and
    `installer/product.py` (`PRODUCT_NAME`, `DISCLAIMER`). A rename is one edit in each place.
  - The Spotify-green accent (#1ED760) on black is still the UI's look. Colours alone are not registered marks
    here, but together with a Spot- name they lean toward Spotify trade dress. Revisit with counsel.
  - Internal identifiers keep the legacy `disc-spotify` prefix: repo, paths (`/usr/data/disc-spotify`),
    socket, `S99disc_spotify`, `DISC_*` env vars, binaries, archive names, the update COMPAT string and protocol
    fields. Installed devices and the update path depend on them. They are not user-facing.
- **Safer naming options** (each needs a trademark clearance search):
  - Coined names: "Orbit", "Halo Player", "Spindle", "Groove Ring", "Roundplay".
  - Descriptor line: "*X* — an unofficial streaming client for the SNOWSKY DISC; requires your own Spotify Premium
    account".
  - Avoid "Spoti-", "-ify", "Sp0tify", "Connect" and "DISC" as the lead word.

---

## 4. FiiO / SNOWSKY: trademarks, firmware, circumvention, warranty

- **Trademarks:** "FiiO" is a registered mark. "SNOWSKY" was filed at the USPTO by Guangzhou FiiO Electronics
  (serial 98360871, filed 17 Jan 2024; [Justia](https://trademark.justia.com/owners/guangzhou-fiio-electronics-technology-co-ltd-5282253)).
  A "Snowsky" EU application reportedly failed after opposition by Sky
  ([Law360](https://www.law360.co.uk/amp/articles/2348465); owner and status unconfirmed).
  - "DISC" is a product name, weak on its own, but "SNOWSKY DISC" together identifies FiiO's product.
  - Use these marks only referentially ("for the SNOWSKY DISC"), never as the product name or logo.
  - Don't use FiiO or SNOWSKY artwork or product photos owned by FiiO.
  - Keep "not affiliated with or endorsed by FiiO, SNOWSKY or Ingenic", as diskOS does.
- **Firmware redistribution:** FiiO's firmware is proprietary. We found no public licence or EULA granting
  redistribution. The current design avoids redistribution: each user downloads the official zip from
  `fiio-firmware.fiio.net`, and images are built locally. **Never sell or host the zip, extracted rootfs, a built
  image or pre-flashed devices.** Hosting a mirror "for convenience" would be plain copyright infringement.
- **Anti-circumvention (FiiO side):** the diskOS code we vendor decrypts FiiO's OTA chunks with a fixed
  AES-256-CBC password (`fo123`, `diskos_installer/imagebuild.py`). It then repacks the rootfs. diskOS calls the
  encryption "obfuscation, not protection". Legally, weak encryption can still be an "effective" measure (see
  *Universal v. Reimerdes*, CSS), although *Lexmark v. Static Control* (6th Cir. 2004) refused protection where
  the code was otherwise freely readable.
  - Defences: [§1201(f)](https://www.law.cornell.edu/uscode/text/17/1201) (reverse engineering *for interoperability
    of an independently created program*, including making the means available "solely" for that purpose);
    [EU Software Directive 2009/24/EC Art. 5–6](https://eur-lex.europa.eu/eli/dir/2009/24/oj).
  - The US Copyright Office's triennial exemptions
    ([37 CFR 201.40](https://www.ecfr.gov/current/title-37/chapter-II/subchapter-A/part-201/section-201.40)) cover
    jailbreaking smartphones and "portable all-purpose mobile computing devices", smart TVs, voice assistants and
    routers, plus repair. A dedicated music player is **not clearly covered**. The exemptions also never cover
    *trafficking* (selling the tool).
  - **Selling an installer that contains this decryption step is a moderate risk.** It is mitigated by FiiO
    publishing the zip openly, by the fixed public key, and by the interoperability purpose. Keep the
    decryption step in the upstream MIT diskOS code, unmodified, and attribute it.
- **The stock AirPlay receiver and DACP integration** were analysed by disassembly (`helper/README.md`, `docs/research`).
  This is interoperability reverse engineering of a lawfully owned device. Lower risk, but keep research notes free
  of copied FiiO code.
- **Warranty and consumer angle:**
  - FiiO's warranty excludes products "repaired or altered unless done or approved by FiiO", and service is decided
    by regional agents ([FiiO local warranty statement](https://fiio.com/newsinfo/43924.html),
    [Parts Express copy](https://parts-express.com/pedocs/warranty/fiio-manufacturer-warranty.pdf)).
  - In the US, the Magnuson-Moss Warranty Act generally bars tying warranty coverage to using only the maker's
    parts or software. The manufacturer must show the modification caused the defect
    ([FTC guide](https://www.ftc.gov/business-guidance/resources/businesspersons-guide-federal-warranty-law)).
    EU and UK statutory conformity rights are against the *seller*, and software-caused damage can be excluded.
  - **Practical exposure for us:** if a paid flash bricks a device (NAND write, power loss), buyers will look to
    *us*. Consumer law in the EU, UK and India limits how far "as is" disclaimers work for paid products. We are a
    paid seller; diskOS is a hobbyist.
  - Keep restore-to-stock prominent, require charged batteries, and consider insurance or entity formation.
  - We found no public FiiO statement on diskOS or other custom firmware.

---

## 5. Can we legally sell it? Options compared

| Option | Open-source licences | Spotify | FiiO | Verdict |
|---|---|---|---|---|
| **A. Sell the app/installer; user supplies their own FiiO zip** | Feasible. GPL UI (+ helper, unless relicensed) source goes to buyers, who may redistribute free. Native can be proprietary (only MPL files published). | **Directly prohibited** (Policy IV.2.1 "sale ... of a Streaming SDA"; user Terms "non-commercial"; §1201 trafficking amplified by sale). | Moderate (decryption tool, warranty, bricking liability). | **Licences allow it; Spotify terms do not.** High risk. |
| **B. Free download + paid licence key** (key checked in proprietary native) | Key must live in the non-GPL service (a GPL-UI key can be legally stripped). Same source duties as A. | **Directly prohibited** (IV.2.2 "in-app payment or monetization initiated via a Streaming SDA"). Worst optics: monetising Spotify playback. | As A | High risk. Also adds DRM and a licence server (privacy, export). |
| **C. Donationware** (free, full source, donations off-device on a website / GitHub Sponsors / Ko-fi) | Simplest. Everything can stay GPL/MIT. | Still unauthorised, but closest to the tolerated raspotify/spotifyd posture. Keep donation links off the device so it isn't "monetization initiated via" the app. | Same technical issues, but no paid-seller consumer liability. | **Lowest-risk route**, still not risk-free. Rename and drop the logo first. |
| D. Sell hardware (pre-flashed DISCs) | GPLv3 Installation Information applies. We would redistribute FiiO firmware, kernel and BusyBox without source. | As A | **Copyright infringement of FiiO firmware** | Not viable without FiiO |
| E. Partnership | n/a | Spotify Commercial Hardware/eSDK or Soloist (needs MIPS) | FiiO as eSDK applicant | Only fully legitimate route to a *paid* Spotify feature |
| F. Sell a non-Spotify product (diskOS-based UI, themes, local-library features) and keep Spotify a free optional module | GPL UI source duties | Spotify module free and separately distributed | As A | Viable commercial angle that avoids IV.2 |

**What must stay open (all options):**
- the whole `mq_ui` UI (diskOS + our Spotify screens), `diskos-artdec`, `diskos-bootprobe`;
- the diskOS host tools' sources;
- the MPL files (Symphonia, our Ogg patch, CA bundle);
- the helper, while it remains GPL.

**What can be proprietary:**
- `native/` (`disc-resident-service`, `disc-trust`, patched librespot): no copyleft dependency forces it open;
- `helper/`, after relicensing by its sole author with libdbus under AFL-2.1;
- our firmware recipe, updater, init scripts and installer wrapper (MIT now; they could be closed, but that gains
  little).

The UI↔native split must remain a clean IPC boundary (section 2.2).

---

## 6. Checklist: what we must do before selling (or even publicly releasing)

This is the historical commercial-research checklist. Use
[PUBLICATION.md](PUBLICATION.md) for the current free/open-source delivery plan
and verified status. The owner chose Riffnook (formerly SpotiDisc) and optional donations;
this list is not authorization to rename the product, introduce paid features,
or relicense components. Its unresolved legal questions remain research items.

Historical recommendations:

1. [ ] **Rename the product, repo and any domain.** Nothing with "Spotify"/"Spoti" or "DISC" as the brand. Use
   referential phrasing only, plus the non-affiliation disclaimer (Spotify AB, FiiO, SNOWSKY, Ingenic).
   User-facing name is now **Riffnook** (owner choice, 20 Oct 2026; supersedes SpotiDisc, see section 3.6). The repo
   and internal identifiers keep `disc-spotify`.
2. [x] **Remove the Spotify logo** (`ui/spotify_brand_icon.h`, uses in `ui/spotify/build.c` and `settings.c`).
   Done in October 2026. Spotify-Green accent styling remains; see section 3.6.
3. [ ] **Decide the Spotify posture with counsel.** Do not sell a Spotify streaming client or licence key unless
   there is written permission (Spotify partnership or eSDK). Don't ship N-7 Spotify Connect commercially.
   Re-examine use of Spotify's desktop client ID.
4. [ ] **Disclose the new-account playback limitation** (librespot#1649) and the risk that Spotify may break or block
   the client at any time. For any paid route, define a refund policy for this.
5. [ ] **GPL Corresponding Source:**
   - Publish the exact UI and helper source plus build scripts, Dockerfiles and toolchain recipes for each release
     tag, publicly (the repo is currently **private**: a private link does not satisfy §6).
   - Ship source in or next to every download.
   - Add an on-device "Licenses / About" screen with the GPL notice and the source URL.
6. [ ] **Complete `ui/licenses/`:** MIT-JSMN, full musl COPYRIGHT, MIT-qrcodegen, TJpgDec and CC-BY-4.0
   (Font Awesome) plus source/attribution notes are now included. A SQLite/md5/stb_image note remains to be checked.
7. [ ] **Native/helper notice bundle:** generate with `cargo about` / `cargo deny`. Include librespot MIT, OpenSSL
   Apache-2.0, Unicode-3.0, BSD-3, Zlib, BSL-1.0, MPL-2.0 and the libdbus COPYING (helper). Record the
   `priority-queue` MPL election.
8. [ ] **MPL source:** publish `native/third_party/symphonia-format-ogg` (and note upstream Symphonia sources).
9. [ ] **Choose and record licences explicitly:**
   - Add SPDX headers to `firmware/`, `installer/` and `native/service` files.
   - The root `LICENSE` holder now correctly reads "disc-spotify contributors".
   - If closing `native/` or relicensing `helper/`, do it *before* the first public release, by the sole author,
     and confirm no third-party GPL code was imported.
10. [ ] **Installer packaging:** keep verifying that zips contain no FiiO zip, rootfs, image, keys or credentials.
    Keep the diskOS host-tool source with every platform zip. Never publish a `DISC_DEV_SSH=1` build.
11. [ ] **FiiO:**
    - Never host or mirror the firmware.
    - Keep the decryption step as upstream unmodified MIT code with attribution.
    - Use FiiO/SNOWSKY marks only referentially.
    - Consider asking FiiO for a no-objection letter.
12. [ ] **Consumer protections:** clear risk warnings before flashing, restore instructions, battery checks, terms of
    sale and a liability cap (as far as local law allows), and a privacy notice. The vault stays on the device; a
    licence server would change that.
13. [ ] **Community:** tell b0hemia (diskOS) about the fork and any commercial plans. This isn't legally required
    under the GPL, but diskOS is donation-funded and its goodwill matters.
14. [ ] **Export control** (if selling a closed binary with OpenSSL): check US EAR mass-market self-classification
    (5D992/740.17(b)(1)) or the open-source "publicly available" route for the published parts.

---

## 7. Risks ranked by severity

| # | Risk | Severity | Likelihood | Mitigation |
|---|---|---|---|---|
| 1 | **Spotify contractual, trademark and §1201 claims from selling an unauthorised streaming client** (C&D, DMCA takedowns, store and payment removal, possible suit) | Critical | High if paid; medium if free | Don't sell the Spotify client. Choose donationware or a partnership. Rename and drop the logo. |
| 2 | **Product stops working** (new-account audio-key failures since Dec 2025, client-ID blocks, API breaks) causing refunds, chargebacks and consumer-law claims | High | Already occurring | Don't take money for Spotify playback. Disclose the limitation. Monitor librespot. Evaluate Soloist if a MIPS build appears. |
| 3 | **Trademark: product name and Spotify logo** | High | Unassessed for Riffnook (logo removed) | Owner chose Riffnook on 20 Oct; name clearance remains unverified. Use plain-text referential use and disclaimers. |
| 4 | **User account bans** for buyers (Spotify ToS breach) causing reputational and consumer harm | High | Medium | Prominent warnings. Avoid behaviour that looks like abuse (rate limits, no caching or downloading). |
| 5 | **GPL non-compliance** (private repo, missing notices, incomplete Corresponding Source) leading to licence termination (GPLv3 §8) and diskOS-contributor claims | Medium-High | Medium (gaps exist today) | Checklist items 5–8 |
| 6 | **Device bricking liability** as a paid seller | Medium | Low-medium | Keep upstream safety gates. Restore-to-stock. Terms of sale. Insurance or entity. |
| 7 | **FiiO firmware decryption and anti-circumvention** (trafficking in a tool) | Medium | Low (FiiO tolerates diskOS so far) | §1201(f) interoperability framing. Upstream code unchanged. No redistribution. Ask FiiO. |
| 8 | **FiiO/SNOWSKY trademark** misuse | Medium | Low if referential | Referential use and disclaimer only |
| 9 | **IPC boundary challenged** (claim that native is a GPL derivative of the UI) | Low-Medium | Low | Keep the protocol public, separate processes, no shared code |
| 10 | **AI-authorship weakens copyright** in proprietary native/helper code | Low-Medium | Unknown | Document human authorship and review. Lawyer question. |
| 11 | **Font RFN / CC-BY attribution** slips | Low | Medium | Licences screen and notices |
| 12 | **SPL DDR-parameter provenance**, Dropbear CVE, export control | Low | Low | Inherit upstream disclosure. Track the Dropbear update. Do EAR classification. |

---

## 8. Open questions for a lawyer

1. In our target markets (US, EU, UK, India), does selling an installer for a librespot-based client expose the
   seller to DMCA §1201(a)(2)/(b) or InfoSoc Art. 6 trafficking claims, given users are paying Premium
   subscribers? Does a free or donationware distribution materially change that?
2. Is the device using Spotify's desktop client ID (`65b708073fc0480ea92a077233ca87bd`) without authorisation a
   separate problem (misrepresentation, unauthorised access, CFAA or national equivalents)?
3. Are we bound by the Spotify Developer Terms and Policy at all, given no developer app is registered? Which
   Spotify claims (inducing breach of the user Terms, trademark, unfair competition) are realistic against a
   non-party seller?
4. What exact referential wording and UI labelling ("Spotify" as a plain-text source label, "for Spotify Premium")
   is defensible under nominative fair use and EU TMR Art. 14 without a logo licence?
5. Does selling GPL-3.0+ UI software for an existing consumer device (not selling the device) trigger the GPLv3
   §6 "User Product" Installation Information duty, given the signed combined updater? Is the mask-ROM full-flash
   path enough?
6. Is our JSON-over-Unix-socket boundary sufficient to keep `native/` outside the GPL UI's "work based on the
   Program" in your jurisdiction?
7. Given heavy AI assistance in `native/` and `helper/`, what copyright can the author assert, and how should
   human authorship be documented if we want a proprietary licence?
8. Does the installer's decryption of FiiO's OTA (fixed public password) count as circumventing an "effective"
   technological measure? Do §1201(f) or EU Software Directive Art. 6 cover distributing it, including for sale?
   Would a no-objection letter from FiiO resolve this?
9. Do the about 332 bytes of factory DDR parameters in the diskOS SPL, or the AirPlay receiver public key derived
   from FiiO's binary, raise any copyright or trade-secret issue for a commercial distributor?
10. What consumer-law obligations (EU Digital Content Directive conformity, refunds, liability caps) apply if a
    paid product stops working because a third party (Spotify) blocks it, or if a flash bricks a device?
11. Should we operate through a company (liability shield) before any sale? What terms of sale and EULA for a
    product that is partly GPL?
12. Export control: does a closed binary with statically linked OpenSSL need a US EAR self-classification report
    or other filings for worldwide online sale?
13. Is approaching Spotify (Soloist MIPS build, partner program) or FiiO (joint eSDK application) realistic, and
    what would a licence from either need to cover?

---

### Sources

Repository and upstream (local):
- `README.md`, `THIRD_PARTY.md`, `LICENSE`, `ui/COPYING`, `ui/licenses/`, `helper/COPYING`, `helper/README.md`,
  `native/README.md`, `native/Cargo.lock`, `helper/Cargo.lock`, `docs/RELEASING.md`, `docs/INSTALL.md`,
  `docs/ROADMAP.md`, `docs/firmware-audit.json`, `firmware/image/upstream/{LICENSE,NOTICE.md,SPL_SOURCE.md}`,
  `firmware/image/upstream/diskos_installer/imagebuild.py`, `native/service/src/persistence.rs`.
- `~/Documents/Research/snowsky-disc-2026-10-07/diskos/{LICENSE,NOTICE.md,ui/COPYING,licenses/}` and the same
  files in `diskos-disco` (identical NOTICE/LICENSE).

Web (accessed 19 Oct 2026):
- Spotify:
  - [Developer Terms](https://developer.spotify.com/terms)
  - [Developer Policy](https://developer.spotify.com/policy)
  - [Design & Branding Guidelines](https://developer.spotify.com/documentation/design)
  - [Terms of Use](https://www.spotify.com/us/legal/end-user-agreement/)
  - [User Guidelines](https://www.spotify.com/us/legal/user-guidelines/)
  - [Commercial Hardware](https://developer.spotify.com/documentation/commercial-hardware)
  - [Quota modes](https://developer.spotify.com/documentation/web-api/concepts/quota-modes)
  - [Extended access criteria (Apr 2025)](https://developer.spotify.com/blog/2025-04-15-updating-the-criteria-for-web-api-extended-access)
  - [Developer access update (Feb 2026)](https://developer.spotify.com/blog/2026-02-06-update-on-developer-access-and-platform-security)
  - [Soloist announcement](https://developer.spotify.com/blog/2026-08-13-introducing-spotify-soloist)
  - [Soloist docs](https://developer.spotify.com/documentation/soloist)
  - [Soloist downloads](https://developer.spotify.com/documentation/soloist/reference/downloads-and-updates)
  - [Soloist authentication](https://developer.spotify.com/documentation/soloist/concepts/authentication)
- librespot:
  - [LICENSE](https://github.com/librespot-org/librespot/blob/dev/LICENSE)
  - [#1649 audio key error](https://github.com/librespot-org/librespot/issues/1649)
  - [#1737](https://github.com/librespot-org/librespot/issues/1737)
  - [#1583 lossless](https://github.com/librespot-org/librespot/issues/1583)
  - [HN discussion](https://news.ycombinator.com/item?id=49517870)
- Spotify enforcement:
  - [GitHub DMCA mirror (re-unplayplay)](https://git.randommeaninglesscharacters.com/github/dmca/commit/61ef99d4a55856b733099c39eacf6c5aaf667e9b)
  - [TorrentFreak (SpotifyDL)](https://torrentfreak.com/?p=266758)
  - [Digital Music News (EeveeSpotify)](https://www.digitalmusicnews.com/?p=327432)
  - [Tecnoblog (XSpotify)](https://tecnoblog.net/noticias/spotify-exige-remocao-programa-baixa-musicas-streaming/)
- Licences:
  - [GPLv3](https://www.gnu.org/licenses/gpl-3.0.html)
  - [GPL FAQ](https://www.gnu.org/licenses/gpl-faq.html)
  - [Selling Free Software](https://www.gnu.org/philosophy/selling.html)
  - [MPL-2.0 FAQ](https://www.mozilla.org/en-US/MPL/2.0/FAQ/)
  - [OFL-1.1](https://openfontlicense.org/open-font-license-official-text/)
  - [OFL FAQ](https://openfontlicense.org/ofl-faq/)
  - [Font Awesome Free](https://fontawesome.com/license/free)
  - [BusyBox licence](https://busybox.net/license.html)
- Law:
  - [17 U.S.C. §1201](https://www.law.cornell.edu/uscode/text/17/1201)
  - [37 CFR 201.40](https://www.ecfr.gov/current/title-37/chapter-II/subchapter-A/part-201/section-201.40)
  - [Directive 2001/29/EC](https://eur-lex.europa.eu/eli/dir/2001/29/oj)
  - [Directive 2009/24/EC](https://eur-lex.europa.eu/eli/dir/2009/24/oj)
  - [Directive 2019/770](https://eur-lex.europa.eu/eli/dir/2019/770/oj)
  - [EU TMR 2017/1001](https://eur-lex.europa.eu/eli/reg/2017/1001/oj)
  - [FTC warranty guide](https://www.ftc.gov/business-guidance/resources/businesspersons-guide-federal-warranty-law)
  - [US Copyright Office AI](https://www.copyright.gov/ai/)
- FiiO:
  - [FiiO warranty statement](https://fiio.com/newsinfo/43924.html)
  - [FiiO warranty (Parts Express)](https://parts-express.com/pedocs/warranty/fiio-manufacturer-warranty.pdf)
  - [SNOWSKY USPTO listing (Justia)](https://trademark.justia.com/owners/guangzhou-fiio-electronics-technology-co-ltd-5282253)
  - [Law360 on the EU "Snowsky" mark](https://www.law360.co.uk/amp/articles/2348465)
