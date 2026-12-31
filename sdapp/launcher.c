// SPDX-License-Identifier: MIT
// FiiO V2.73 starts this process from the card. Returning hands back the display and audio.
#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <limits.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/file.h>
#include <sys/prctl.h>
#include <sys/stat.h>
#include <sys/wait.h>
#include <unistd.h>

#ifndef APP_DATA
#define APP_DATA "/usr/data/disc-spotify"
#define APP_RUN "/run/disc-spotify"
#define WIFI_START "./wifi.sh"
#endif

static volatile sig_atomic_t stopping;
static void stop(int signum) { (void)signum; stopping = 1; }

static int private_dir(const char *path) {
    struct stat st;
    if (mkdir(path, 0700) && errno != EEXIST) return -1;
    return lstat(path, &st) || !S_ISDIR(st.st_mode) || st.st_uid != geteuid() ||
           (st.st_mode & 07777) != 0700;
}

// FAT/exFAT cannot express the private executable permissions required by the service.
// Only the small audio worker and its two libraries need to be staged in RAM.
static int stage(const char *source, const char *destination) {
    unsigned char block[16384];
    struct stat st;
    int in = open(source, O_RDONLY | O_NOFOLLOW | O_CLOEXEC | O_NONBLOCK);
    if (in < 0) return -1;
    int result = -1, out = -1;
    if (fstat(in, &st) || !S_ISREG(st.st_mode) || st.st_size < 1 || st.st_size > 512*1024)
        goto done;
    out = open(destination, O_WRONLY | O_CREAT | O_EXCL | O_CLOEXEC, 0700);
    if (out < 0) goto done;
    for (off_t left = st.st_size; left > 0;) {
        ssize_t n = read(in, block, left > (off_t)sizeof block ? sizeof block : (size_t)left);
        if (n <= 0 || write(out, block, n) != n) goto done;
        left -= n;
    }
    result = 0;
done:
    close(in);
    if (out >= 0 && close(out)) result = -1;
    return result;
}

static pid_t spawn(char *const args[]) {
    pid_t parent = getpid();
    pid_t pid = fork();
    if (pid != 0) return pid;
    signal(SIGTERM, SIG_DFL);
    signal(SIGINT, SIG_DFL);
    signal(SIGHUP, SIG_DFL);
    if (prctl(PR_SET_PDEATHSIG, SIGTERM) || getppid() != parent) _exit(126);
    execv(args[0], args);
    _exit(127);
}

static int finished(pid_t pid, int *status) {
    pid_t result = waitpid(pid, status, WNOHANG);
    return result == pid || (result < 0 && errno == ECHILD);
}

static void retire(pid_t pid) {
    int status;
    if (pid <= 0 || finished(pid, &status)) return;
    kill(pid, SIGTERM);
    for (int i = 0; i < 120; i++) {
        if (finished(pid, &status)) return;
        usleep(50000);
    }
    kill(pid, SIGKILL);
    while (waitpid(pid, &status, 0) < 0 && errno == EINTR) {}
}

int main(void) {
    char path[PATH_MAX];
    ssize_t n = readlink("/proc/self/exe", path, sizeof path - 1);
    if (n <= 0 || (size_t)n >= sizeof path - 1) return 1;
    path[n] = 0;
    char *name = strrchr(path, '/');
    if (!name) return 1;
    *name = 0;
    if (chdir(path)) return 1;
    umask(0077);
    setenv("PATH", "/usr/sbin:/usr/bin:/sbin:/bin", 1);
    unsetenv("LD_PRELOAD");
    unsetenv("LD_LIBRARY_PATH");
    struct sigaction sa = {.sa_handler = stop};
    sigaction(SIGTERM, &sa, NULL);
    sigaction(SIGINT, &sa, NULL);
    sigaction(SIGHUP, &sa, NULL);
    if (private_dir(APP_RUN) || private_dir(APP_DATA) || private_dir(APP_DATA "/vault")) return 1;
    int lock = open(APP_RUN "/sd.lock", O_CREAT | O_RDWR | O_NOFOLLOW | O_CLOEXEC, 0600);
    if (lock < 0 || flock(lock, LOCK_EX | LOCK_NB)) return 1;

    int result = 1, status = 0;
    pid_t service = -1, ui = -1, wifi = -1;
    const char *files[] = {"disc-audio", "libdisc_hw.so.1", "libtinyalsa.so.1"};
    char *paths[] = {APP_RUN "/disc-audio", APP_RUN "/libdisc_hw.so.1", APP_RUN "/libtinyalsa.so.1"};
    for (size_t i = 0; i < sizeof files / sizeof *files; i++) {
        unlink(paths[i]);
        if (stage(files[i], paths[i])) goto done;
    }
    // Never inherit a loud setting from an earlier session.
    unlink(APP_RUN "/volume");
    if (access(WIFI_START, R_OK) == 0)
        wifi = spawn((char *[]){"/bin/sh", WIFI_START, NULL});
    service = spawn((char *[]){"./disc-resident-service", "--resident-service",
                    "--manage-audio-helper", "--audio-helper", paths[0], NULL});
    if (service <= 0) goto done;
    ui = spawn((char *[]){"./riffnook-ui", NULL});
    if (ui <= 0) goto done;
    while (!stopping) {
        if (finished(ui, &status)) {
            ui = -1;
            result = WIFEXITED(status) ? WEXITSTATUS(status) : 1;
            break;
        }
        if (finished(service, &status)) {
            service = -1;
            break;
        }
        if (wifi > 0 && finished(wifi, &status)) wifi = -1;
        usleep(100000);
    }
done:
    retire(ui);
    retire(service);
    retire(wifi);
    for (size_t i = 0; i < sizeof paths / sizeof *paths; i++) unlink(paths[i]);
    unlink(APP_RUN "/volume");
    return stopping ? 0 : result;
}
