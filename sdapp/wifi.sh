#!/bin/sh
# SPDX-License-Identifier: MIT
# V2.73 stops networking on hand-off. Reuse the networks saved in Settings.
# No passwords are passed on the command line, logged or copied to the card.
exec </dev/null >/dev/null 2>&1
config=/usr/data/wpa_supplicant.conf
[ -r "$config" ] || exit 0
pidof wpa_supplicant udhcpc >/dev/null && exit 0
radio=
dhcp=
clock=
cleanup() {
    trap - EXIT INT TERM HUP
    for child in "$clock" "$dhcp" "$radio"; do
        if [ -n "$child" ]; then
            kill "$child" 2>/dev/null
            wait "$child" 2>/dev/null
        fi
    done
}
trap cleanup EXIT
trap 'exit 0' INT TERM HUP
rfkill unblock wifi || exit 1
ifconfig wlan0 up || exit 1
wpa_supplicant -i wlan0 -c "$config" &
radio=$!
udhcpc -i wlan0 -f &
dhcp=$!
# The DISC has no RTC. Only request a clock sync if it still has the factory date.
if [ "$(date +%Y)" -lt 2026 ] && ! pidof ntpd; then
    for attempt in 1 2 3 4 5 6 7 8 9 10; do
        kill -0 "$radio" && kill -0 "$dhcp" || exit 1
        if [ "$(cat /sys/class/net/wlan0/operstate)" = up ] && ip -4 route | grep -q '^default '; then
            ntpd -n -q -p pool.ntp.org &
            clock=$!
            wait "$clock"
            clock=
            break
        fi
        sleep 2
    done
fi
wait "$radio"
radio=
