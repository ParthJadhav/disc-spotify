/* Host-only test of the local-init Spotify receiver guard. The guard block is extracted verbatim from
 * overlay/main.c (BEGIN/END spotify-receiver-guard markers) by the Makefile; no device, socket or account.
 * A temporary tree stands in for /proc: <pid>/exe symlinks, like the kernel's, resolve to an executable.
 * spotify_helper_path() is checked with the caller's uid as owner (root is required on the device). */
#include <dirent.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <unistd.h>
#include "receiver_guard.inc"

static char root[256];
static int failures, checks;
static void check(int got, int want, const char *what) {
    checks++;
    if(got != want) { failures++; printf("FAIL %s: got %d want %d\n", what, got, want); }
}
static void path(char *out, size_t n, const char *rel) { snprintf(out, n, "%s/%s", root, rel); }
static void file(const char *rel) {
    char p[512]; path(p, sizeof p, rel); FILE *f = fopen(p, "w");
    if(!f || fputs("elf\n", f) < 0 || fclose(f)) { perror(p); exit(2); }
}
static void dir(const char *rel) { char p[512]; path(p, sizeof p, rel); if(mkdir(p, 0700)) { perror(p); exit(2); } }
static void exe(const char *pid, const char *target_rel) {
    char d[64], l[512], t[512]; snprintf(d, sizeof d, "proc/%s", pid); dir(d);
    snprintf(d, sizeof d, "proc/%s/exe", pid); path(l, sizeof l, d); path(t, sizeof t, target_rel);
    if(symlink(t, l)) { perror(l); exit(2); }
}
static void drop(const char *rel) { char p[512]; path(p, sizeof p, rel); if(unlink(p)) { perror(p); exit(2); } }
static const char *proc_path(void) { static char p[512]; path(p, sizeof p, "proc"); return p; }
static int owned(void) {
    char proc[512], helper[512]; path(proc, sizeof proc, "proc"); path(helper, sizeof helper, "bin/disc-audio");
    return spotify_helper_running(proc, helper);
}

int main(int argc, char **argv) {
    if(argc != 2 || snprintf(root, sizeof root, "%s/guard", argv[1]) >= (int)sizeof root || mkdir(root, 0700)) {
        fprintf(stderr, "usage: receiver_guard_test <private empty dir>\n"); return 2;
    }
    dir("proc"); dir("bin");
    file("bin/mq_player"); file("bin/disc-resident-service"); file("bin/other");
    exe("1", "bin/other"); exe("1160", "bin/mq_player"); exe("10501", "bin/disc-resident-service");
    dir("proc/net");                                                     /* non-PID entries carry no exe */

    /* No helper installed: never "owned", whatever runs (service absent must not read as busy). */
    check(owned(), 0, "helper not installed");
    file("bin/disc-audio");
    /* Installed but not running (the observed failure's later state: service exited). */
    check(owned(), 0, "helper installed, not running");
    /* Native running without its helper does not own the receiver. */
    check(owned(), 0, "native only");
    /* A non-PID name pointing at the helper (e.g. /proc/self of some reader) is ignored. */
    exe("self", "bin/disc-audio"); exe("12a", "bin/disc-audio");
    check(owned(), 0, "non-PID entries ignored");
    /* Helper process alive: owned. */
    exe("10506", "bin/disc-audio");
    check(owned(), 1, "helper running");
    /* Kernel threads / exited processes: exe unresolvable, skipped without hiding a real match. */
    exe("2", "bin/missing");
    check(owned(), 1, "dangling exe skipped, helper still found");
    /* Helper exits: ownership ends, local init resumes. */
    drop("proc/10506/exe");
    check(owned(), 0, "helper exited");
    /* Identity is device+inode, not path text: a replaced executable at the path is a different program. */
    /* The kernel's exe link stays on the image's inode; a hard link holds that inode across the replacement. */
    { char a[512], b[512]; path(a, sizeof a, "bin/disc-audio"); path(b, sizeof b, "bin/held-image");
      if(link(a, b)) { perror(b); exit(2); } }
    exe("10507", "bin/held-image");
    check(owned(), 1, "new helper running");
    drop("bin/disc-audio"); file("bin/disc-audio");
    check(owned(), 0, "running image no longer the installed helper");
    /* A directory at the helper path is not an installed helper. */
    drop("bin/disc-audio"); dir("bin/disc-audio");
    check(owned(), 0, "helper path is a directory");
    /* DISC_AUDIO_HELPER_PATH binding: the RAM-run development helper is a different inode from the installed one. */
    { char ram[512]; uid_t me = getuid(); const char *dflt = SPOTIFY_AUDIO_HELPER;
      dir("tmp"); file("tmp/disc-audio"); path(ram, sizeof ram, "tmp/disc-audio");
      #define MODE(m) do { if(chmod(ram, m)) { perror(ram); exit(2); } } while(0)
      check(spotify_helper_path(NULL, me) == dflt, 1, "unset: installed default");
      MODE(0755);
      check(spotify_helper_path(ram, me) == ram, 1, "valid configured RAM helper bound");
      exe("10601", "tmp/disc-audio");
      check(spotify_helper_running(proc_path(), spotify_helper_path(ram, me)), 1, "configured RAM helper running");
      check(spotify_helper_running(proc_path(), spotify_helper_path(NULL, me)), 0, "default path misses RAM helper");
      drop("proc/10601/exe");
      check(spotify_helper_running(proc_path(), spotify_helper_path(ram, me)), 0, "configured RAM helper exited");
      check(spotify_helper_path("tmp/disc-audio", me) == dflt, 1, "relative path rejected");
      check(spotify_helper_path("", me) == dflt, 1, "empty path rejected");
      MODE(0775); check(spotify_helper_path(ram, me) == dflt, 1, "group-writable rejected");
      MODE(0757); check(spotify_helper_path(ram, me) == dflt, 1, "world-writable rejected");
      MODE(0755); check(spotify_helper_path(ram, me + 1) == dflt, 1, "wrong owner rejected");
      if(me != 0) check(spotify_helper_path(ram, 0) == dflt, 1, "non-root file rejected for root owner");
      check(spotify_helper_path("/bin/sh", 0) != dflt, 1, "root-owned regular file accepted for root owner");
      drop("tmp/disc-audio");
      check(spotify_helper_path(ram, me) == dflt, 1, "absent configured path rejected");
      dir("tmp/disc-audio");
      check(spotify_helper_path(ram, me) == dflt, 1, "configured directory rejected");
      #undef MODE
    }
    /* Unreadable or absent /proc: not owned (fails toward the previous behaviour, never toward busy). */
    char helper[512]; path(helper, sizeof helper, "bin/other");
    check(spotify_helper_running("/nonexistent-proc-for-guard-test", helper), 0, "no proc");
    /* The real host /proc (or its absence on macOS) never yields a false match for an unrelated file. */
    check(spotify_helper_running("/proc", helper), 0, "host proc, unrelated helper");

    printf("receiver guard checks %d, failures %d. %s\n", checks, failures, failures ? "FAIL" : "PASS");
    return failures ? 1 : 0;
}
