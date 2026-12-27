#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <limits.h>
#include <poll.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/un.h>
#include <time.h>
#include <unistd.h>

/* Compile against the existing MIPS SDK's actual Linux headers. */
_Static_assert(sizeof(void *) == 4, "target must have 32-bit pointers");
_Static_assert(sizeof(struct ucred) == 12, "unexpected peer credential ABI");
static const char path[] = "/usr/data/disc-spotify/catalog.sock";
static const char status_request[] = "{\"v\":7,\"command\":\"status\"}\n";
static const char completion_request[] = "{\"v\":7,\"command\":\"completion\"}\n";
static const char queue_request[] = "{\"v\":7,\"command\":\"queue_status\"}\n";

static int64_t now_ns(void) {
    struct timespec t;
    if (clock_gettime(CLOCK_MONOTONIC, &t)) return -1;
    return (int64_t)t.tv_sec * 1000000000 + t.tv_nsec;
}
static int wait_fd(int fd, short events, int64_t end) {
    for (;;) {
        int64_t now = now_ns();
        if (now < 0 || now >= end) return -1;
        struct pollfd p = { .fd = fd, .events = events };
        int timeout = (int)((end - now + 999999) / 1000000);
        int n = poll(&p, 1, timeout);
        if (n < 0 && errno == EINTR) continue;
        if (n <= 0 || (p.revents & POLLNVAL)) return -1;
        now = now_ns();
        if (now < 0 || now >= end) return -1;
        /* Permit recv on HUP to consume a complete final response. */
        if (p.revents & (events | POLLHUP | POLLERR)) return 0;
    }
}
static int same_node(const struct stat *a, const struct stat *b) {
    return a->st_dev == b->st_dev && a->st_ino == b->st_ino &&
        a->st_mode == b->st_mode && a->st_uid == b->st_uid && a->st_gid == b->st_gid;
}
static int safe_parent(const char *name, int private) {
    struct stat s;
    return !lstat(name, &s) && S_ISDIR(s.st_mode) && s.st_uid == 0 &&
        (!private || (s.st_mode & 0777) == 0700);
}
int main(int argc, char **argv) {
    int fd = -1, result = 1;
    struct stat before, after, output;
    const char *request = status_request;
    size_t request_size = sizeof status_request - 1;
    if (argc == 2 && !strcmp(argv[1], "--completion")) {
        request = completion_request;
        request_size = sizeof completion_request - 1;
    } else if (argc == 2 && !strcmp(argv[1], "--queue-status")) {
        request = queue_request;
        request_size = sizeof queue_request - 1;
    } else if (argc != 1) goto done;
    if (fstat(STDOUT_FILENO, &output) || !S_ISFIFO(output.st_mode)) goto done;
    if (!safe_parent("/usr", 0) || !safe_parent("/usr/data", 0) ||
        !safe_parent("/usr/data/disc-spotify", 1)) goto done;
    if (lstat(path, &before) || !S_ISSOCK(before.st_mode) || before.st_uid != 0 ||
        (before.st_mode & 0777) != 0600) goto done;
    int64_t start = now_ns();
    if (start < 0) goto done;
    int64_t end = start + 750000000;
    fd = socket(AF_UNIX, SOCK_STREAM | SOCK_NONBLOCK | SOCK_CLOEXEC, 0);
    if (fd < 0) goto done;
    struct sockaddr_un address;
    memset(&address, 0, sizeof address);
    address.sun_family = AF_UNIX;
    memcpy(address.sun_path, path, sizeof path);
    if (connect(fd, (struct sockaddr *)&address,
                (socklen_t)(offsetof(struct sockaddr_un, sun_path) + sizeof path))) {
        if (errno != EINPROGRESS || wait_fd(fd, POLLOUT, end)) goto done;
        int error = 0;
        socklen_t length = sizeof error;
        if (getsockopt(fd, SOL_SOCKET, SO_ERROR, &error, &length) || error) goto done;
    }
    struct ucred peer;
    socklen_t size = sizeof peer;
    if (getsockopt(fd, SOL_SOCKET, SO_PEERCRED, &peer, &size) || size != sizeof peer ||
        peer.uid != 0 || peer.pid <= 1 || lstat(path, &after) || !same_node(&before, &after)) goto done;
    size_t sent = 0;
    while (sent < request_size) {
        if (wait_fd(fd, POLLOUT, end)) goto done;
        ssize_t n = send(fd, request + sent, request_size - sent, MSG_NOSIGNAL);
        if (n < 0 && (errno == EINTR || errno == EAGAIN || errno == EWOULDBLOCK)) continue;
        if (n <= 0) goto done;
        sent += (size_t)n;
    }
    char reply[32768];
    size_t used = 0;
    for (;;) {
        if (used == sizeof reply || wait_fd(fd, POLLIN, end)) goto done;
        ssize_t n = recv(fd, reply + used, sizeof reply - used, 0);
        if (n < 0 && (errno == EINTR || errno == EAGAIN || errno == EWOULDBLOCK)) continue;
        if (n <= 0) goto done;
        used += (size_t)n;
        char *line = memchr(reply, '\n', used);
        if (line) {
            if (line != reply + used - 1) goto done;
            break;
        }
    }
    int64_t finished = now_ns();
    if (lstat(path, &after) || !same_node(&before, &after) || finished < 0 || finished >= end) goto done;
    int flags = fcntl(STDOUT_FILENO, F_GETFL);
    if (flags < 0 || fcntl(STDOUT_FILENO, F_SETFL, flags | O_NONBLOCK)) goto done;
    sent = 0;
    while (sent < used) {
        if (wait_fd(STDOUT_FILENO, POLLOUT, end)) goto done;
        ssize_t n = write(STDOUT_FILENO, reply + sent, used - sent);
        if (n < 0 && (errno == EINTR || errno == EAGAIN || errno == EWOULDBLOCK)) continue;
        if (n <= 0) goto done;
        sent += (size_t)n;
    }
    result = 0;
done:
    if (fd >= 0) close(fd);
    if (result) fputs("catalog_status_failed\n", stderr);
    return result;
}
