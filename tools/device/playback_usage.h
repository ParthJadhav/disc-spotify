/* SPDX-License-Identifier: GPL-3.0-or-later */
/* Optional snapshots for the private development probe. Read only the four
 * processes validated in the idle window, in UI, native, audio, player order.
 * Emit no process names, identifiers or raw /proc contents. */
#ifndef PLAYBACK_USAGE_H
#define PLAYBACK_USAGE_H
#include <fcntl.h>
#include <unistd.h>

#ifndef PROFILE_PROC
#define PROFILE_PROC "/proc"
#endif

enum { WATCH_COUNT = 4 };
struct watched_process { uint64_t pid, start; };
struct usage {
    uint64_t ticks[WATCH_COUNT], rss_kib[WATCH_COUNT], available_kib;
    bool valid;
};
static struct watched_process watched[WATCH_COUNT];
static long ticks_per_second, page_kib;

/* Linux emits stat and the first lines of meminfo in a single short
 * read. Require complete lines before accepting any field. */
static bool read_proc(const char *path, char *line, size_t size) {
    int fd = open(path, O_RDONLY | O_CLOEXEC);
    if (fd < 0) return false;
    ssize_t n = read(fd, line, size - 1);
    close(fd);
    if (n <= 0) return false;
    line[n] = 0;
    char *last = strrchr(line, '\n');
    if (!last) return false;
    *last = 0;
    return true;
}

static bool read_usage(unsigned i, uint64_t *ticks, uint64_t *rss) {
    char path[sizeof(PROFILE_PROC) + 32], line[1024];
    snprintf(path, sizeof(path), PROFILE_PROC "/%" PRIu64 "/stat", watched[i].pid);
    if (!read_proc(path, line, sizeof(line))) return false;
    /* stat field 2 can contain spaces, newlines and closing parentheses. */
    char *end = strrchr(line, ')'), *save = NULL;
    if (!end) return false;
    uint64_t user = 0, system = 0, start = 0, pages = 0;
    char *token = strtok_r(end + 1, " \n", &save);
    for (unsigned field = 3; field <= 24; field++) {
        if (!token) return false;
        if ((field == 14 && !number(token, &user)) ||
            (field == 15 && !number(token, &system)) ||
            (field == 22 && !number(token, &start)) ||
            (field == 24 && !number(token, &pages))) return false;
        token = strtok_r(NULL, " \n", &save);
    }
    if (start != watched[i].start || system > UINT64_MAX - user ||
        !pages || pages > UINT32_MAX / (uint64_t)page_kib) return false;
    *ticks = user + system;
    *rss = pages * page_kib;
    return true;
}

static bool watch_processes(char **args) {
    ticks_per_second = sysconf(_SC_CLK_TCK);
    long bytes = sysconf(_SC_PAGESIZE);
    if (ticks_per_second <= 0 || bytes < 1024 || bytes % 1024) return false;
    page_kib = bytes / 1024;
    for (unsigned i = 0; i < WATCH_COUNT; i++) {
        struct watched_process *p = &watched[i];
        uint64_t ticks, rss;
        if (!number(args[2*i], &p->pid) || !p->pid || p->pid > INT32_MAX ||
            !number(args[2*i+1], &p->start) || !p->start || !read_usage(i, &ticks, &rss))
            return false;
        for (unsigned j = 0; j < i; j++)
            if (watched[j].pid == p->pid) return false;
    }
    return true;
}

static bool sample_usage(struct usage *sample, bool finish) {
    for (unsigned i = 0; i < WATCH_COUNT; i++) {
        uint64_t now;
        if (!read_usage(i, &now, &sample->rss_kib[i]) || now < sample->ticks[i]) return false;
        sample->ticks[i] = now - sample->ticks[i];
    }
    if (!finish) return true;
    char info[2048], *save = NULL;
    if (!read_proc(PROFILE_PROC "/meminfo", info, sizeof(info))) return false;
    for (char *line = strtok_r(info, "\n", &save); line; line = strtok_r(NULL, "\n", &save)) {
        if (strncmp(line, "MemAvailable:", 13)) continue;
        char *value = line + 13;
        value += strspn(value, " \t");
        char *unit = value + strspn(value, "0123456789");
        if (strcmp(unit, " kB")) return false;
        *unit = 0;
        return number(value, &sample->available_kib);
    }
    return false;
}

static void print_usage(const struct usage *sample) {
    printf(" %" PRIu64, sample->available_kib);
    for (unsigned i = 0; i < WATCH_COUNT; i++)
        printf(" %" PRIu64 " %" PRIu64, sample->ticks[i], sample->rss_kib[i]);
}
#endif
