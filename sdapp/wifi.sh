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
    if [ -n "$dhcp" ]; then
        interface=wlan0 /usr/share/udhcpc/default.script deconfig
        ifconfig wlan0 down
    fi
}
trap cleanup EXIT
trap 'exit 0' INT TERM HUP
rfkill unblock wifi || exit 1
ifconfig wlan0 up || exit 1
wpa_supplicant -i wlan0 -c "$config" &
radio=$!
udhcpc -i wlan0 -f &
dhcp=$!
# The DISC has no RTC. DHCP may take longer than the first TLS attempt.
# Retry while the clock still has the factory date and we own the connection.
delay=2
while [ "$(date +%Y)" -lt 2026 ] && ! pidof ntpd; do
    kill -0 "$radio" && kill -0 "$dhcp" || exit 1
    if [ "$(cat /sys/class/net/wlan0/operstate)" = up ] && ip -4 route | grep -q '^default '; then
        # The DISC ships the full ntpd. Its -p takes a PID filename, not a peer.
        if command -v ntpdate >/dev/null; then
            ntpdate -b -u pool.ntp.org &
        else
            # Use the firmware's configured servers and permit a large initial step.
            ntpd -n -g -q &
        fi
        clock=$!
        wait "$clock"
        clock=
        [ "$(date +%Y)" -lt 2026 ] || break
    fi
    sleep "$delay" &
    clock=$!
    wait "$clock"
    clock=
    if [ "$delay" -lt 30 ]; then delay=$((delay * 2)); fi
done
wait "$radio"
radio=
