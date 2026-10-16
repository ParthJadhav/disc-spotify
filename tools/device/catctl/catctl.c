/* Development tool: send one JSON request line to the player's catalog socket and print the reply.
 *   catctl '{"v":8,"command":"info"}'
 * Same-user peer only (the socket is 0600 root). Never logs or stores replies; account data stays on screen. */
#define _GNU_SOURCE
#include <poll.h>
#include <stdio.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/un.h>
#include <unistd.h>
#include <stdlib.h>

int main(int argc, char **argv) {
    const char *path = getenv("CATALOG_SOCKET") ? getenv("CATALOG_SOCKET") : "/usr/data/disc-spotify/catalog.sock";
    if(argc != 2 || strlen(argv[1]) > 510) { fprintf(stderr, "usage: catctl JSON (<=510 bytes)\n"); return 2; }
    int fd = socket(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC, 0);
    struct sockaddr_un a = { .sun_family = AF_UNIX };
    snprintf(a.sun_path, sizeof a.sun_path, "%s", path);
    if(fd < 0 || connect(fd, (struct sockaddr *)&a, sizeof a)) { perror("connect"); return 1; }
    char line[520]; int n = snprintf(line, sizeof line, "%s\n", argv[1]);
    if(write(fd, line, (size_t)n) != n) { perror("write"); return 1; }
    static char reply[65536]; size_t got = 0;
    for(;;) {
        struct pollfd p = { .fd = fd, .events = POLLIN };
        if(poll(&p, 1, 15000) <= 0) { fprintf(stderr, "timeout\n"); return 1; }
        ssize_t r = read(fd, reply + got, sizeof reply - 1 - got);
        if(r <= 0) break;
        got += (size_t)r; if(memchr(reply, '\n', got) || got == sizeof reply - 1) break;
    }
    reply[got] = 0; fputs(reply, stdout); if(!got || reply[got - 1] != '\n') putchar('\n');
    close(fd); return got ? 0 : 1;
}
