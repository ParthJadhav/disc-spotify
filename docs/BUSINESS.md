# Go-to-market plan: paid add-on

Researched 19 October 2026. This is a planning document, not legal or tax advice. Prices, fees and policies below
come from the cited pages on this date and change often. Re-check them before launch. Licensing decisions belong in
[LICENSING.md](LICENSING.md), which another agent is writing. Spotify terms and scale constraints belong in
[PRODUCTION-SPOTIFY.md](PRODUCTION-SPOTIFY.md). Neither file exists yet. This plan must not contradict them.

## Summary

- **Main finding:** charging money for the Spotify streaming app itself goes against Spotify's published rules.
  Spotify's Developer Policy §IV.2(1) bans "the sale, whether integrated or as a standalone product, of a Streaming
  SDA ... or sale of access to any of the foregoing". Spotify's Terms of Use limit the service to "personal,
  non-commercial use". All three merchant-of-record platforms we checked have policies a paid unofficial client could
  break. This is the biggest risk, and it outweighs the likely revenue (see [Market size](#1-market-size-signals)).
  Get advice from a lawyer before charging for anything that streams Spotify.
- **Recommended structure:** the Spotify app stays free and open-source (GPL UI, MIT native service). Money comes from
  supporter payments, plus an optional paid **"Pro" pack of features that have nothing to do with Spotify**. For
  example: round-UI themes, a Subsonic/Navidrome browser, podcasts from RSS feeds, an EQ preset manager, a sleep
  timer. A paid prebuilt Spotify installer (the way Ardour sells builds of its free code) is an option only after
  that legal advice.
- **Price:** **$15 one-time**. This covers every 1.x update. 2.x upgrades cost 50% for existing owners. During the
  beta it costs **$9 early-bird**, and early-bird buyers also get 2.0. Refunds: 14 days, no questions asked. The
  first 30 days also carry a "works on your device or your money back" promise. Donations use the same $15 as the
  suggested amount.
- **Platform:** donations through **GitHub Sponsors** (0% fees on personal accounts) and **Ko-fi** (0% on tips).
  Sales go through **Lemon Squeezy**: merchant of record, 5% + 50¢, license-key API included. **Polar** is the
  alternative: same base fee, built for open-source developers. Avoid Gumroad for sales: its fees come to roughly
  12.9% + 80¢ per sale. Before listing, ask the platform in writing whether it accepts the product.
- **Expected revenue:** small. Roughly $1k-$13k in year one (estimate below). Treat it as funding for hardware and
  time, not as a business. That is one more reason not to take on the Spotify risk.

## 1. Market size signals

| Signal | Value (19 Oct 2026) | Read |
|---|---|---|
| Device price | Roughly $70 at launch (499 CNY, China), ~$80 / £80 at global launch in Jan 2026, $80-$99 at retail now | An add-on priced at about 15-20% of the device is an impulse buy. More than that is a hard sell. |
| Unit sales | **Not published.** FiiO does not release unit figures, and none were found for the DISC or Echo Mini. | The total market cannot be measured directly. The GitHub figures below are the best proxies. |
| [b0hemia/diskos](https://github.com/b0hemia/diskos) (the custom firmware we build on) | 75 stars, 16 forks, 15 issues total (8 open). Created 26 Aug 2026 (54 days ago). v1.2.1 released 14 Oct. Has a Ko-fi. Many installer forks are mirrored on GitHub. | Tiny and very new, but active. No issue asks for Spotify or other streaming. |
| [zmd22/diskos-disco](https://github.com/zmd22/diskos-disco) (an alternative round UI) | 17 stars in 13 days, v2.5.4. Already has a Music Assistant speaker mode and a Navidrome "Disc Shelf". | Shows modders want networked music. Also a competitor or partner for non-Spotify Pro features. |
| GitHub search "snowsky" | 57 repos. Most are Echo Mini tools (23-28 stars each); `snowsky-disc-qemu` has 3. | The brand has a small, real tinkerer community. |
| Head-Fi | One official thread ("Echoes of Time: SNOWSKY DISC ... Officially Released!") and a showcase page with reviews. Posters ask for UI and sorting improvements and report firmware bugs. | Owners complain about the UI. That supports a "polished round UI" pitch. |
| Reddit | Reddit and its mirrors blocked our tools, so no counts were collected. One r/DigitalAudioPlayer DISC post appeared in search results. | **To do:** count DISC posts and Spotify mentions in r/DigitalAudioPlayer and r/headphones by hand. |
| Reviews | Headfonics, Moonstar, Porta-Fi, MobileAudiophile, Audiophile Heaven, HiFiOasis. HiFiOasis lists "Music Streaming Support: No" and mentions unstable software. | Every reviewer frames the DISC as an offline player. Today's Spotify workarounds are AirPlay or USB DAC from a phone. Spotify running on the device itself would be a new story worth covering. |
| Spotify-on-niche-hardware demand | [Nocturne](https://github.com/usenocturne/nocturne) (Spotify on the dead Car Thing): 411 stars, Discord, donations only. [librespot](https://github.com/librespot-org/librespot): 7.3k stars. [spotify-tui](https://github.com/Rigellute/spotify-tui): 19.4k stars, archived 2024. Mighty Vibe sold a ~$85 offline Spotify clip player. | People want Spotify away from their phone. Every comparable community client is free, funded by donations. |

**Funnel estimate.** These are our assumptions, not data:

- **Engaged DISC modders:** roughly 75 diskOS stars × 5-20 users per star = 400-1,500 people who will flash custom
  firmware within a year. Flashing needs mask-ROM mode and a 20-minute write from macOS or Linux, which limits reach.
- **Spotify Premium share:** about 40-60% of those modders.
- **Paid conversion:** about 20-40% of eligible users, given that a free build-from-source path exists.

| Scenario | Paid users | Net revenue at ~$13 per sale |
|---|---|---|
| Conservative | ~100 | ~$1.3k |
| Base | ~300 | ~$4k |
| Optimistic, if a reviewer video spreads | ~1,000 | ~$13k |

Supporting other round or Ingenic players later is the only real way to grow this.

## 2. Comparable products and pricing

| Product | Model | Price | Takeaway |
|---|---|---|---|
| Rockbox, diskOS, Nocturne, KOReader, Onion OS | Free and open source, donations (diskOS and Nocturne use Ko-fi / Buy Me a Coffee) | $0 | This is the norm for custom firmware. Nocturne is the closest match (Spotify on non-Spotify-approved hardware) and stays donation-only. |
| [Ardour](https://discourse.ardour.org/t/the-paywall-and-related-matters/105989) | Source is GPL and free. Ready-made binaries cost a minimum $1. $45+ covers a major version. Or $1/$4/$10 per month. | $1-$45 | The best example of **selling convenience for GPL software**: buyers pay for builds and support, not for the right to use it. Mirrors of the builds caused community friction but not legal trouble. |
| [Sleeve](https://replay.software/sleeve) (Spotify / Apple Music widget for Mac) | One-time, no subscription | $5.99-$7.99 | Paid companion apps for Spotify exist, but they only control the official app through official channels. They don't stream. |
| Poweramp (Android music player) | One-time unlock after a trial | ~$5 | Price anchor for a "better player app". |
| [Volumio Premium](https://help.volumio.com/en/articles/100-what-is-volumio-premium-plan) | Open core: the free OS plus paid streaming integrations (Tidal, Qobuz), multiroom, CD | €6.49/mo or €59.99/yr (raised later) | Open-core music OS. It sells only **licensed** service integrations. |
| [Rebble](https://help.rebble.io/subscription/) (keeps Pebble watches working) | Free tier, plus $3/month for voice and weather | $36/yr | A subscription works when there are real server costs. We have none: librespot talks to Spotify directly. |
| Roon | Subscription or lifetime | ~$120/yr, $699 lifetime (forum-reported) | The audiophile ceiling. Not comparable to an $80 player. |
| reMarkable Connection Utility | AGPL, donationware ($12 suggested, per a third party) | PWYW | A device utility under a copyleft license, funded voluntarily. |
| Gumroad / Ko-fi device mods | Many listings for themes and game mods. One mod moved from Gumroad to Ko-fi after Gumroad blocked it. | $5-$30 | Platforms do remove gray-area mods. Plan for losing a payment platform. |

**One-time vs subscription.** For hardware add-ons with no server cost, a one-time price (Sleeve, Poweramp, Ardour's
per-major tier) beats a subscription. Buyers already pay Spotify every month, and subscription fatigue is real.
Charge per major version so major rewrites can be paid for later. Use a subscription only if we add a real hosted
service, such as remote log upload with a support reply, or hosted artwork and lyrics caching.

## 3. Where to sell, and fees

### Platforms

| Platform | Fee | Merchant of record (handles VAT/sales tax) | Payouts | License keys | Policy risk |
|---|---|---|---|---|---|
| [Gumroad](https://gumroad.com/pricing) | 10% + $0.50 on direct sales, **plus** card processing (~2.9% + $0.30, per secondary sources). 30% on Discover marketplace sales. Fees are not returned on refunds. | Yes, since 1 Jan 2025 | Weekly (Fridays). 7-day hold. $10 minimum ($100 for unverified accounts per some 2026 reports). PayPal ~2% outside the US. | Yes. Public `POST /v2/licenses/verify`, no auth needed. Response shows `refunded` and `chargebacked`. | Permissive, but it has blocked mods before |
| [Lemon Squeezy](https://www.lemonsqueezy.com/pricing) (owned by Stripe since 2024) | 5% + $0.50. Extras: +1.5% international, +1.5% PayPal, +0.5% subscriptions, +5% abandoned-cart recoveries, +3% affiliate. | Yes | Twice a month. US bank free, non-US Stripe payouts 1%, PayPal $0.50 (US) or 3% capped at $30. | Yes. License API: `activate`, `validate`, `deactivate`. | Bans products "for which you do not hold a proper license or intellectual property rights". Stores can be "placed in review or suspended without notice". |
| [Polar](https://polar.sh/resources/pricing) | Starter 5% + $0.50, +1.5% international cards. $15 per dispute. | Yes | Stripe pass-through: $2 per active month + 0.25% + $0.25 per payout | Yes. License-key benefit with activation limits, expiry and rotation. Validate: `POST /v1/customer-portal/license-keys/validate`. | Acceptable-use item 18 bans "Services to circumvent the rules, paywalls or terms of other services". Does enhanced due diligence. |
| [Paddle](https://www.paddle.com/pricing) | 5% + $0.50 (custom pricing under $10) | Yes | Not stated publicly | Not built in | Strictest. §4 bans products that infringe or enable infringement of another party's "terms and conditions". |
| [Ko-fi](https://help.ko-fi.com/hc/en-us/articles/10792069957661-How-Tax-Works-on-Ko-fi) | 0% on tips. 5% on shop sales on the free plan (0% with Gold). Stripe/PayPal fees on top. | **No.** The seller calculates and pays VAT and sales tax. | Instant, through your Stripe or PayPal account | No | Low for donations |
| [GitHub Sponsors](https://docs.github.com/en/sponsors/sponsoring-open-source-contributors/about-sponsorships-fees-and-taxes) | **0%** from personal accounts. Up to 6% from organizations. | Not applicable: these are sponsorships, not sales | Through GitHub | No | Lowest. Good for one-time "supporter" payments. |

Stripe's own merchant-of-record product ("Stripe Managed Payments") may become the long-term home for Lemon Squeezy
sellers. Only one secondary source says this, so it is unconfirmed. Watch for it, but don't depend on it.

### What we keep per sale

| Sale | Gumroad direct | Lemon Squeezy | Polar Starter | Ko-fi shop (free plan) |
|---|---|---|---|---|
| $15, US card | $12.27 | $13.75 | $13.75 | $13.52, before VAT you owe yourself |
| $15, non-US card | ~$12.0 | $13.53 | $13.53 | same, plus your own VAT filing |
| $15, non-US PayPal | ~$11.9 | $13.30 | not applicable | same |
| $9 early-bird, US card | $7.04 | $8.05 | $8.05 | $8.03 |

The fixed $0.50 per sale hurts small prices. Below $9, fees take more than 10%. Don't go lower.

Payout notes:

- **Merchant of record vs Ko-fi:** with a merchant of record, you are paid as the seller to the platform. That avoids
  EU/UK VAT registration, which non-EU sellers otherwise owe from the first sale.
- **Income tax:** still yours on all platforms.
- **Frozen funds:** if a platform suspends the store over Spotify's terms, the money it holds can be frozen.
  Withdraw payouts regularly.

### How a license key gates downloads and updates

The rules, so the design stays compatible with the GPL (see [Licensing](#5-licensing-gpl-and-open-core-options)):

- **The key gates our download service only, never the software.** The GPL UI and the device never check a license.
- **Building from source stays free and documented.**
- **Buyers may redistribute what they receive.** The GPL and MIT licenses allow it. We accept some leakage, as Ardour
  does.

```
buyer ──pays──> Lemon Squeezy ──email──> license key
                     ▲  validate/activate
                     │
installer CLI ──POST /v1/entitle {key, install_id, want: "1.4.0"}──> tiny proxy (e.g. Cloudflare Worker)
   │                       checks: product/variant, status active, not refunded,
   │                       requested major ≤ licensed major, ≤ 3 activations
   │<── 10-min presigned URL to component tarball / .dspu
   │<── signed entitlement token {lic: sha256(key)[:16], max_major: 1, iat}
   ▼
build image locally from the user's own FiiO zip (unchanged INSTALL.md flow)
   or copy disc-spotify-update.dspu to the SD card (unchanged UPDATING.md flow)
```

- **Installer:** `disc_installer.py build --license KEY` (or a prompt). The entitlement token is cached in
  `~/.disc-spotify/`, so later `update` commands need no key. `install_id` is a random UUID per computer. Never send
  a device serial, Spotify account or IP-derived identifier.
- **Proxy:** it hides provider product IDs, rate-limits guessing, lets us switch providers without shipping a new
  installer, and handles refunds:
  - Lemon Squeezy: `POST https://api.lemonsqueezy.com/v1/licenses/activate` (`license_key`, `instance_name`), then
    `/v1/licenses/validate` (`license_key`, `instance_id`).
  - Gumroad: `POST https://api.gumroad.com/v2/licenses/verify` (`product_id`, `license_key`,
    `increment_uses_count=false`), rejecting `purchase.refunded` or `purchase.chargebacked`.
  - Polar: `POST /v1/customer-portal/license-keys/validate` (`key`, `organization_id`).
  - Refunds: a webhook revokes the license.
- **On the device:** nothing changes. The device keeps verifying only our release signature (UPDATING.md). It never
  phones home, and it keeps working forever after a refund, a platform shutdown or our disappearance. That is also
  the honest answer to "what if the store goes away".
- **Updates:** "Free updates for 1.x" means the proxy serves any 1.x bundle to a token with `max_major: 1`. 2.x needs
  an upgrade purchase, or comes free for early-bird tokens (`max_major: 2`).
- **Cost:** a Cloudflare Worker plus R2 storage fits in the free tier at this volume. Keygen.sh is overkill: its
  free tier caps at 50 licensed users (aggregator data).

## 4. Price recommendation

**$15 one-time license. Covers all 1.x updates. 2.x upgrades cost 50% ($7.50) for 1.x owners.**

Why $15:

1. It is about 15-19% of an $80-$99 device: still an impulse buy.
2. It sits between the cheap player apps ($5-$8 for Sleeve and Poweramp) and per-major-version pricing ($45 for
   Ardour). It reflects a dedicated device UI plus an installer.
3. At $15, fees stay under 10% on Lemon Squeezy and Polar.
4. A free build-from-source path exists, so the price must feel like "paying for convenience and updates", not a
   barrier.
5. Pay-what-you-want with a $15 minimum lets enthusiasts give $25 or more. Ardour shows people pay above the minimum.

Beta and early-bird plan, in order:

1. **Closed beta, free:** 20-50 testers, invited from diskOS GitHub Discussions and Head-Fi. Requirements: a DISC on
   V2.57 and Spotify Premium. Goal: finish the device-acceptance items the roadmap still lists (F-2 reboot with saved
   login, F-5 power loss and rollback, N-8 robustness) and the M1 UI items. **Take no money before the M3 items F-2,
   F-4, F-5 and F-7 pass on hardware.**
2. **Early access, $9, about 6-8 weeks:** clearly labelled beta. Includes 1.x **and 2.0**, plus the name in
   About → Thanks (opt-in). Cap it at the first 300 licenses or the 1.0 date, whichever comes first.
3. **1.0 at $15:** launch-week coupon for 20% off. No more discounts after that. Frequent sales teach buyers to wait.
4. **Optional supporter tier, $29:** same software, name in the credits, vote on the roadmap. Use it to pass part of
   the revenue to upstream (see [Launch](#6-launch-channels-and-support-plan)).

Refund policy, to show on the product page and in the installer:

- **14 days, no questions asked.** The merchant of record also handles the statutory EU/UK 14-day right of
  withdrawal for digital content.
- **30-day compatibility promise:** full refund if the installer refuses your V2.57 base, or if playback doesn't work
  on a supported setup after one support exchange.
- **If Spotify breaks it:** if Spotify-side changes stop playback and we can't restore it within 30 days, everyone who
  bought in the previous 90 days gets a refund on request. Before purchase, say plainly that the product depends on an
  unofficial protocol that Spotify can break at any time.
- **Platform fees on refunds:** Gumroad and Lemon Squeezy don't return their fees on refunds. That is a cost of doing
  business. Keep about 10% of revenue in reserve.

If the legal review says not to sell the Spotify app, keep the same numbers: a $15 suggested supporter payment
(GitHub Sponsors one-time or Ko-fi), and the $15 / $9 prices move to the non-Spotify Pro pack.

## 5. Licensing, GPL and open-core options

The source of truth is [LICENSING.md](LICENSING.md), still pending. What this plan depends on:

- **Current license split:**
  - `ui/` is a diskOS fork and **GPL-3.0-or-later**.
  - `helper/` keeps **GPL-3.0-or-later** notices.
  - `native/` (our service) is **MIT**, built on librespot (MIT).
  - Anything already published under MIT stays MIT for whoever received it. Only *future* native versions could
    become proprietary.
- **The GPL allows selling copies.** From the GNU GPL FAQ: you can "charge any fee you wish for distributing a copy",
  but "if someone pays your fee and gets a copy, the GPL gives them the freedom to release it to the public". We may
  not add a requirement that recipients pay. Ship complete source to every buyer (RELEASING.md already does).
- **GPLv3 Installation Information (§6):** the DISC is a consumer "User Product". We ship the GPL UI to run on it and
  keep the ability to install updates (signed `.dspu`). So users must be able to install *modified* UI builds. The
  existing ways are diskOS mask-ROM flashing and building an image with your own key. Don't remove them, and never
  make the UI or updater reject a user-built UI.
- **Separate programs:** the UI and native talk over a Unix socket (`catalog.sock`). The GPL FAQ calls "pipes,
  sockets and command-line arguments" mechanisms "normally used between two separate programs". That supports a
  proprietary native service next to the GPL UI, as long as the protocol stays at arm's length. LICENSING.md should
  confirm this.
- **Spotify's terms apply no matter how the code is licensed** (see [Risks](#7-risks)). Option C below is permitted
  by the GPL and is still the riskiest for Spotify.

| Option | What is paid | GPL fit | Spotify / platform risk | Recommendation |
|---|---|---|---|---|
| **A. Everything free, donations** | Nothing. GitHub Sponsors and Ko-fi tips. | Clean | Lowest: the Nocturne model | **Launch with this** |
| **D. Free Spotify + paid Pro pack** | Non-Spotify features: themes and a round-UI pack, Subsonic/Navidrome, podcast RSS, EQ presets, sleep timer, Last.fm. Ships as a separate module that doesn't need Spotify. | Clean if the Pro UI code is GPL and sold as convenience, or if the Pro logic lives in a separate proprietary process | Low to medium. Market it without Spotify. diskos-disco competes with some features (it has Navidrome), so cooperate rather than fork. | **Main revenue path** |
| **B. Free source, paid builds and updates** (Ardour model) | Signed prebuilt installer, update feed, priority support | Clean (see FAQ above) | **High.** This is literally the sale of a streaming client, "integrated" or not | Only with written legal advice |
| **C. Free GPL UI + paid closed native service** | The Spotify engine itself | Probably fine through the socket boundary. Helper stays GPL. | **Highest.** Selling the streaming component directly. It also hits Polar's "circumvent the terms of other services" rule and Paddle §4. Community backlash, since the native code was MIT. | Don't do this |
| **E. Paid support or setup** | One-to-one help with flashing ($20-$30 per session) | Clean | Medium. Selling labour, but tied to Spotify use. | Maybe later, at low volume |

## 6. Launch channels and support plan

### Before launch

- **Rename (blocker).** "DISC Spotify" is risky:
  - Spotify's Developer Policy says a name "should not begin with 'Spot' or be confusing ... to Spotify".
  - The Developer Terms (§VII.1(3)) forbid trademarks or domains containing "Spotify".
  - Use a neutral product name and a descriptive line: "*Unofficial player for Spotify Premium on the SNOWSKY DISC*".
    That nominative use is the same pattern as "Not affiliated with or endorsed by Spotify AB", which Nocturne uses.
  - No Spotify logo, and no Spotify green as the brand colour.
  - The same caution applies to FiiO and SNOWSKY marks: say "for the SNOWSKY DISC", not "SNOWSKY Spotify".
  - **Current name (20 Oct 2026): Riffnook**, replacing SpotiDisc by owner decision. The original mark remains;
    name clearance is unverified. The names live in `ui/product.h` and `installer/product.py`. Earlier
    commercial and SpotiDisc-specific recommendations in this document remain historical research.
- **Upstream first.** Before posting anywhere, tell b0hemia (diskOS) and zmd22 (diskos-disco). Offer to send a share
  of revenue to the diskOS Ko-fi, for example 10% or the $29 tier margin. diskOS is the community gateway, and its
  restore-to-stock path is our safety net.
- **Materials:**
  - A 30-60 second demo video of the round UI on real glass. The circular UI is the hook.
  - A screenshot set from the host renderer.
  - A compatibility matrix: V2.57 only; flashing on macOS (Apple Silicon) and Linux x86-64; Windows can build images
    but not flash them.
  - Plain-language risk text: unofficial, Premium only, can break, restore path.

### Channels, in order

1. **diskOS GitHub Discussions and README links**, with the maintainers' consent. The most qualified audience.
2. **Head-Fi:** the SNOWSKY DISC thread and showcase. Post demo media, not ads.
3. **Reddit:** r/DigitalAudioPlayer, r/headphones (check the self-promotion rules), and r/FiiO if it exists (check the
   rules first). Post as a free, open-source project at first. That lowers the risk with Spotify, with the community
   and with subreddit rules.
4. **Reviewers who covered the DISC:** Headfonics, Moonstar Reviews, Porta-Fi, MobileAudiophile, Audiophile Heaven,
   HiFiOasis. Offer the demo video and a beta key.
5. **Hacker News "Show HN", the Hackaday tips line, Liliputing:** an open-source angle ("Spotify on a $80 round
   Linux player, MIPS, LVGL, librespot"). Only after 1.0 is stable. A spike in attention also raises Spotify's
   awareness.
6. **A mailing list or waitlist** (Buttondown or GitHub Discussions "Announcements"), started now, for the $9 window.

### Support plan

- **Bugs:** GitHub Issues with templates (device base, installer OS, log export from F-8 with no account data).
  Public, so others can find answers.
- **Questions:** GitHub Discussions. Pin a "known issues / Spotify outage" thread and watch librespot's issue tracker,
  because protocol breakage shows up there first.
- **License and refund issues:** through the store's email. Target a reply within 48 hours. Refunds go through the
  merchant of record, so we never handle card data.
- **Bricked or stuck devices:** the documented diskOS restore-to-stock path (INSTALL.md). Never debug a buyer's
  device over SSH with their Spotify vault on it. Ask them to sign out first.
- **Workload:** at 300-1,000 users, expect about 2-5 hours a week, with peaks after each FiiO firmware release or
  Spotify change. Don't start a Discord until volume justifies moderators.
- **End of life:** if we stop, publish the final build and a note. Devices keep working because there is no
  on-device license check.

## 7. Risks

1. **Spotify terms (critical).**
   - **Developer Policy §IV.2(1):** bans "the sale ... of a Streaming SDA ... or sale of access". §IV.2(2) bans
     "in-app payment or monetization".
   - **Developer Terms §III.1.1:** limit distribution to "Approved Devices", which Spotify must approve in writing.
     §IV.2.1(2) bans reverse-engineering.
   - **Terms of Use:** service only for "personal, non-commercial use"; users "will not redistribute, sell or
     transfer the Spotify Service".
   - **User Guidelines:** ban "reverse-engineering ..." and "circumventing any technology used by Spotify".
   - **librespot's own README:** "Using this code to connect to Spotify's API is probably forbidden by them. Use at
     your own risk."
   - **Our client ID:** `native/service/src/service.rs` and `persistence.rs` sign in with the `CLIENT` constant. That is the
     official Spotify desktop client ID that librespot uses.
     Charging for software that identifies itself as Spotify's own client makes the commercial case much weaker.
     Registering our own client ID would mean accepting the Developer Terms, which ban selling a streaming app
     outright.
   - **Enforcement:** precedents exist (ReVanced's Spotify patch, EeveeSpotify, XSpotify). Each received a DMCA
     takedown with anti-circumvention claims, though those were Premium-unlock or ripping tools. Free librespot
     projects (spotifyd, raspotify, Nocturne) have been left alone so far. Making money would change how we look.
   - **Official route:** Spotify's hardware programme (eSDK, Spotify Connect certification) accepts **companies only**
     and requires certification and a distribution agreement. FiiO could apply. We can't.
   - **Users:** their Spotify accounts could be flagged. Disclose this.
2. **Payment platform (high).** Paddle §4 and Polar's acceptable-use item 18 could clearly apply. Lemon Squeezy and
   Gumroad could suspend without notice. If a store is frozen, its balance is frozen. Mitigations: ask in writing
   before listing, keep payouts frequent, and keep donation channels as a fallback.
3. **Naming and trademarks (high, easy fix).** Rename before any public launch (see above).
4. **FiiO (medium).** FiiO firmware is never redistributed (good). A future FiiO firmware could change the base or
   block mask-ROM flashing. We support V2.57 only. Flashing may affect the warranty. Say so.
5. **Bricking liability (medium).** mask-ROM restore lowers the risk. Clear warnings, the refund policy and the
   merchant of record's consumer terms cover the rest. Consumer law can't be fully disclaimed in the EU or UK.
6. **GPL compliance (low if followed).** Ship complete corresponding source with every binary. Never put a license
   check in the GPL UI or helper. Keep the GPLv3 Installation Information path open. LICENSING.md must confirm the
   UI and helper licenses, and the socket-boundary argument for any proprietary native.
7. **Small market (medium).** Revenue may not cover support time. Keep costs near zero: no servers beyond the
   free-tier entitlement proxy.
8. **Upstream relationship (medium).** diskOS has a Ko-fi and is GPL. Selling a fork without cooperating would hurt
   community goodwill, which is our main distribution channel.

## 8. Next steps (decisions for the owner)

1. Get a lawyer's opinion on options B, D and E against Spotify's Developer Policy and Terms. Until then, launch as
   Option A.
2. Pick the new product name. Update branding in the README, About screen and icon (tracked in F-7).
3. Write to the diskOS and diskos-disco maintainers about cooperation and revenue sharing.
4. Ask Lemon Squeezy (and Polar as the backup) in writing whether they accept the Pro pack. Describe it accurately.
5. Build the entitlement proxy and the `--license` installer flag only after steps 1 and 4. The free path ships first.
6. Collect the Reddit counts by hand to firm up the funnel.

## Sources

- Price and launch: [MusicTech, 6 Jan 2026](https://musictech.com/news/gear/fiio-snowsky-disc/),
  [Nerdschalk](https://nerdschalk.com/fiio-launches-snowsky-disc-dap-with-circular-touch-screen-2tb-storage/),
  [Headfonics](https://headfonics.com/fiio-snowsky-disc-review/),
  [MobileAudiophile](https://mobileaudiophile.com/daps/snowsky-disc-review-fiios-retro-mini-touchscreen-dap/),
  [Moonstar Reviews](https://moonstarreviews.net/fiio-snowsky-disc-review.htm),
  [HiFiOasis](https://www.hifioasis.com/dap/snowsky-disc/),
  [Audiophile Heaven](https://www.audiophile-heaven.com/2026/05/fiio-snowsky-disc-pure-music-player-review-teal-winter-oracle.html),
  [WiFiHiFi](https://wifihifi.com/fiio-launches-snowsky-disc-nostalgic-player/)
- Community: [b0hemia/diskos](https://github.com/b0hemia/diskos) and
  [issues](https://github.com/b0hemia/diskos/issues), [zmd22/diskos-disco](https://github.com/zmd22/diskos-disco),
  GitHub API counts (19 Oct 2026),
  [Head-Fi thread](https://www.head-fi.org/threads/echoes-of-time-snowsky-disc-pure-audio-player-is-officially-released.979352/),
  [Head-Fi showcase](https://www.head-fi.org/showcase/snowsky-disc.28949/)
- Comparables: [Nocturne](https://github.com/usenocturne/nocturne), [usenocturne.com](https://usenocturne.com),
  [Notebookcheck on Nocturne](https://www.notebookcheck.net/Abandoned-Spotify-Car-Thing-revived-by-free-firmware-that-restores-original-functionality-and-then-some.1085973.html),
  [librespot](https://github.com/librespot-org/librespot), [spotify-tui](https://github.com/Rigellute/spotify-tui),
  [Ardour pricing discussion](https://discourse.ardour.org/t/the-paywall-and-related-matters/105989),
  [Sleeve](https://replay.software/sleeve), [Sleeve on the App Store](https://apps.apple.com/app/id1606145041),
  [Poweramp price (Slickdeals)](https://slickdeals.net/f/15443965-poweramp-full-version-unlocker-android-app-2-google-play),
  [Volumio Premium](https://help.volumio.com/en/articles/100-what-is-volumio-premium-plan),
  [Volumio prices thread](https://community.volumio.com/t/prices-in-volumio-premium/61873),
  [Rebble subscription](https://help.rebble.io/subscription/),
  [Roon lifetime pricing thread](https://community.roonlabs.com/t/lifetime-price-increase-499-699/84339/868),
  [RCU](https://davisr.me/projects/rcu),
  [Mighty (Global Sources)](https://www.globalsources.com/knowledge/the-mighty-player-is-an-85-ipod-shuffle-for-spotify/),
  [Gumroad mod moved to Ko-fi](https://k1t0k1tn.gumroad.com/l/commissionUNCENSOR)
- Platforms: [Gumroad pricing](https://gumroad.com/pricing),
  [Gumroad fees analysis](https://checkoutpage.com/blog/gumroad-fees),
  [Gumroad payouts](https://gumroad.com/help/article/13-getting-paid),
  [Gumroad license verify](https://www.mintlify.com/antiwork/gumroad/api/licenses/verify),
  [Lemon Squeezy pricing](https://www.lemonsqueezy.com/pricing),
  [Lemon Squeezy fees](https://docs.lemonsqueezy.com/help/getting-started/fees),
  [Lemon Squeezy prohibited products](https://docs.lemonsqueezy.com/help/getting-started/prohibited-products),
  [Lemon Squeezy License API](https://docs.lemonsqueezy.com/api/license-api),
  [Lemon Squeezy validate](https://docs.lemonsqueezy.com/api/license-api/validate-license-key),
  [Stripe acquires Lemon Squeezy](https://finextra.com/pressarticle/101686/stripe-acquires-lemon-squeezy),
  [Stripe Managed Payments (secondary)](https://fungies.io/lemon-squeezy-stripe-acquisition-saas-founders-2026/),
  [Paddle pricing](https://www.paddle.com/pricing),
  [Paddle prohibited products](https://www.paddle.com/help/start/intro-to-paddle/what-am-i-not-allowed-to-sell-on-paddle),
  [Polar pricing](https://polar.sh/resources/pricing),
  [Polar license keys](https://polar.sh/docs/features/benefits/license-keys),
  [Polar acceptable use](https://polar.sh/docs/merchant-of-record/acceptable-use),
  [Ko-fi tax](https://help.ko-fi.com/hc/en-us/articles/10792069957661-How-Tax-Works-on-Ko-fi),
  [Ko-fi fees (secondary)](https://schoolmaker.com/blog/ko-fi-pricing),
  [GitHub Sponsors fees](https://docs.github.com/en/sponsors/sponsoring-open-source-contributors/about-sponsorships-fees-and-taxes),
  [Keygen (GetApp)](https://www.getapp.com/it-management-software/a/keygen/)
- Spotify and legal: [Spotify Developer Terms](https://developer.spotify.com/terms),
  [Spotify Developer Policy](https://developer.spotify.com/policy),
  [Spotify Terms of Use](https://www.spotify.com/us/legal/end-user-agreement/),
  [Spotify User Guidelines](https://www.spotify.com/us/legal/user-guidelines/),
  [Spotify commercial hardware](https://developer.spotify.com/documentation/commercial-hardware/),
  [ReVanced DMCA](https://hwlebsworth.com.au/open-source-under-fire-revanced-faces-spotifys-copyright-allegations/),
  [XSpotify takedown](https://sia.hackernoon.com/spotify-hits-windows-software-that-downloads-tracks-and-removes-drm-771m3vts),
  [Roon forum on librespot](https://community.roonlabs.com/t/librespot-and-spotify/25520),
  [GNU GPL FAQ](https://www.gnu.org/licenses/gpl-faq.html)
