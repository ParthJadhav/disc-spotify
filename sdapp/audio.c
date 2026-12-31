// SPDX-License-Identifier: MIT
// DSCP v2 for the V2.73 foreground app. The stock AirPlay receiver is stopped.
#define _GNU_SOURCE
#include <arpa/inet.h>
#include <errno.h>
#include <fcntl.h>
#include <poll.h>
#include <signal.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/un.h>
#include <unistd.h>
#include "output.h"

static volatile sig_atomic_t stopping;
static void stop(int unused) { (void)unused; stopping = 1; }

// Poll even on an idle socket so a termination between read calls cannot strand the DAC.
static int receive(int fd, void *buffer, size_t left) {
    struct pollfd p = {.fd = fd, .events = POLLIN};
    unsigned char *at = buffer;
    while (left && !stopping) {
        int ready = poll(&p, 1, 200);
        if (!ready || (ready < 0 && errno == EINTR)) continue;
        if (ready < 0) return -1;
        ssize_t n = read(fd, at, left);
        if (n <= 0) return -1;
        left -= n;
        at += n;
    }
    return left ? -1 : 0;
}

static unsigned be32(const unsigned char *p) {
    uint32_t n;
    memcpy(&n, p, sizeof n);
    return ntohl(n);
}

// Same DABR v1 envelope as the AirPlay helper. Direct output needs no receiver key.
static int configure(struct sockaddr_un *addr) {
    unsigned char h[40], unused[4096];
    if (receive(STDIN_FILENO, h, sizeof h) || memcmp(h, "DABR\1\0\0\0", 8) ||
        be32(h+8) != (unsigned)getppid() || be32(h+12) != geteuid()) return -1;
    size_t skip = be32(h+32), len = h[36]*256 + h[37];
    if (skip > sizeof unused || !len || len >= sizeof addr->sun_path ||
        receive(STDIN_FILENO, unused, skip) || receive(STDIN_FILENO, addr->sun_path, len) ||
        addr->sun_path[0] != '/' || strlen(addr->sun_path) != len) return -1;
    return 0;
}

static int serve(int fd) {
    static const unsigned char start[] = {0x44, 0xac, 0, 0, 2, 0, 1, 0};
    enum { START = 1, DATA, FLUSH, STOP };
    int active = 0;
    while (!stopping) {
        unsigned char h[12];
        int16_t pcm[2048];
        if (receive(fd, h, sizeof h) || memcmp(h, "DSCP\2", 5) || h[6] || h[7]) return -1;
        uint32_t len;
        memcpy(&len, h+8, 4); // Both endpoints run on the same little-endian DISC.
        if (len > sizeof pcm || receive(fd, pcm, len)) return -1;
        switch (h[5]) {
        case START:
            if (active || len != sizeof start || memcmp(pcm, start, len) || output_start()) return -1;
            active = 1;
            break;
        case DATA:
            if (!active || !len || len % 4 || output_write(pcm, len / 4)) return -1;
            break;
        case FLUSH:
            if (!active || len || output_flush()) return -1;
            break;
        case STOP:
            if (!active || len || output_stop(1)) return -1;
            break;
        default: return -1;
        }
        h[5] |= 0x80;
        memset(h+8, 0, 4);
        if (send(fd, h, sizeof h, MSG_NOSIGNAL) != sizeof h) return -1;
        if (h[5] == (STOP | 0x80)) return 0;
    }
    return -1;
}

int main(void) {
    struct sigaction sa = {.sa_handler = stop};
    sigaction(SIGTERM, &sa, NULL);
    sigaction(SIGINT, &sa, NULL);
    struct sockaddr_un addr = {.sun_family = AF_UNIX};
    if (configure(&addr)) return 1;
    umask(0177);
    int server = socket(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC, 0);
    if (server < 0 || bind(server, (void *)&addr, sizeof addr)) return 1;
    struct stat original, current;
    if (lstat(addr.sun_path, &original) || listen(server, 1)) return 1;
    puts("{\"state\":1,\"kind\":0,\"entropy_ready\":true,\"cleanup_confirmed\":false}");
    fflush(stdout);
    struct pollfd p = {.fd = server, .events = POLLIN};
    while (!stopping) {
        int ready = poll(&p, 1, 200);
        if (!ready || (ready < 0 && errno == EINTR)) continue;
        if (ready < 0) break;
        int fd = accept(server, NULL, NULL);
        if (fd < 0) break;
        struct ucred peer;
        socklen_t size = sizeof peer;
        int trusted = !getsockopt(fd, SOL_SOCKET, SO_PEERCRED, &peer, &size) &&
                      peer.pid == getppid() && peer.uid == geteuid();
        int failed = trusted && serve(fd);
        close(fd);
        if (failed) break;
    }
    output_stop(0);
    close(server);
    if (lstat(addr.sun_path, &current) || current.st_dev != original.st_dev ||
        current.st_ino != original.st_ino || unlink(addr.sun_path) || !stopping) return 1;
    puts("{\"state\":6,\"kind\":0,\"entropy_ready\":true,\"cleanup_confirmed\":true}");
    return 0;
}
