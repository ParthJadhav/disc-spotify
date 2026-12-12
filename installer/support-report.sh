#!/bin/sh
# Feed to the DISC's BusyBox sh via an existing authorized debug session.
# Never print input, even for malformed records or failing commands.
exec 2>/dev/null
LC_ALL=C
export LC_ALL
set -f
bb() { /bin/busybox "$@"; }
ROOT_UID=0
RUN=/run/disc-spotify
LOG=$RUN/native.log

# The link may drop while the route remains installed. Neither proves internet access.
link=unknown
if read -r state < /sys/class/net/wlan0/operstate; then
    case "$state" in
        up) link=up ;;
        dormant|down|lowerlayerdown|notpresent|testing) link=down ;;
    esac
fi
route=$(bb awk '
    $1=="wlan0" && $2=="00000000" && $4~/^[0-9a-fA-F]*[13579bBdDfF]$/ && $8=="00000000" { up=1 }
    END { print up ? "present" : "absent" }
' /proc/net/route) || route=unknown
case "$(bb date +%Y)" in
    20[01][0-9]|202[0-4]) clock='before 2025' ;;
    20[2-9][0-9]) clock='2025 or later' ;;
    *) clock=unknown ;;
esac
ram=$(bb awk '
    $1=="MemAvailable:" && $2~/^[0-9]+$/ && $3=="kB" {
        print ($2 < 16384 ? "below 16 MiB" : ($2 < 32768 ? "16 to 32 MiB" : "at least 32 MiB"))
        exit
    }
' /proc/meminfo) || ram=unknown
printf 'DISC support report v1\nWi-Fi link: %s\nWi-Fi default route: %s\nClock: %s\nAvailable RAM: %s\n' \
    "$link" "$route" "$clock" "${ram:-unknown}"

# Use S99's private-file rules. Stock BusyBox has ls -n but no stat.
private_log() {
    [ ! -L "$RUN" ] && [ -d "$RUN" ] || return 1
    listing=$(bb ls -ldn "$RUN") || return 1
    set -- $listing
    [ "$#" -eq 9 ] && [ "$9" = "$RUN" ] && [ "$1" = drwx------ ] && [ "$3" = "$ROOT_UID" ] || return 1
    [ ! -L "$LOG" ] && [ -f "$LOG" ] || return 1
    listing=$(bb ls -ldn "$LOG") || return 1
    set -- $listing
    [ "$#" -eq 9 ] && [ "$9" = "$LOG" ] && [ "$1" = -rw------- ] && [ "$2" = 1 ] &&
        [ "$3" = "$ROOT_UID" ] && [ "$5" -le 65536 ]
}

# Only count known markers on complete-looking flat diagnostic lines. Ignore
# free text, fields we do not recognize, successful track selection and old logs.
summarize() {
    { bb dd if="$LOG" bs=65536 count=1 && printf '\nREAD_OK\n'; } | bb awk '
        function bucket(n) { return n > 1 ? "repeated" : (n ? "once" : "none seen") }
        /^\{[^{}]*\}$/ {
            if (/(^\{|,)"event":"resident_service_ready"[,}]/) ready++
            else if (/(^\{|,)"event":"(resident_startup_failed|resident_service_failed|disc_invariant_v1)"[,}]/) failed++
            else if (/(^\{|,)"event":"(disc_playback_contained_v1|disc_playback_failure_v1)"[,}]/) playback++
            else if (/(^\{|,)"event":"qualification_metadata_diagnostic"[,}]/) metadata++
            else if (/(^\{|,)"event":"qualification_audio_key_diagnostic"[,}]/) {
                if (/(^\{|,)"cause":"(ap_refused|legacy_refused)"[,}]/) refused++
                else other++
            }
            else if (/(^\{|,)"event":"disc_scratch_refused_v1"[,}]/) scratch++
        }
        END {
            if ($0 != "READ_OK") exit 1
            print "Service ready: " bucket(ready)
            print "Startup or service errors: " bucket(failed)
            print "Playback errors: " bucket(playback)
            print "Metadata errors: " bucket(metadata)
            print "Audio key refusals: " bucket(refused)
            print "Other audio key errors: " bucket(other)
            print "Scratch space refusals: " bucket(scratch)
        }'
}
if private_log && summary=$(summarize); then
    printf 'Current log: sampled\n%s\n' "$summary"
else
    printf 'Current log: unavailable\n'
fi
