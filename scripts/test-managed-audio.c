/* Host-only fixture in the test container's private IPC namespace.
 * Native execs the launcher by fd. Replace it in place so the real MIPS
 * helper inherits its PID, direct parent, pipes and parent-death signal. */
#include <errno.h>
#include <mqueue.h>
#include <stdio.h>
#include <string.h>
#include <unistd.h>

int main(int argc, char **argv) {
    if (argc == 1) {
        FILE *pid = fopen("/emu/child", "wx");
        if (!pid || fprintf(pid, "%ld\n", (long)getpid()) < 0 || fclose(pid)) return 1;
        execl("/usr/bin/qemu-mipsel", "qemu-mipsel", "-cpu", "P5600", "/helper", (char *)NULL);
        return 1;
    }
    if (argc != 2) return 2;
    if (!strcmp(argv[1], "init")) {
        struct mq_attr attr = {.mq_maxmsg = 32, .mq_msgsize = 8192};
        mqd_t queue = mq_open("/player", O_RDWR | O_CREAT | O_EXCL | O_NONBLOCK, 0600, &attr);
        if (queue == (mqd_t)-1) { perror("create private player queue"); return 1; }
        return mq_close(queue) != 0;
    }
    int activate = !strcmp(argv[1], "mode10");
    if (!activate && strcmp(argv[1], "empty")) return 2;
    /* The driver bounds the wait for a cold activation. A warm receiver
     * must never be reset, including after a successful cold launch. */
    mqd_t queue = mq_open("/player", O_RDONLY | (activate ? 0 : O_NONBLOCK));
    if (queue == (mqd_t)-1) return 1;
    char message[8192];
    static const char mode10[] = "0657000C000A";
    ssize_t size = mq_receive(queue, message, sizeof message, NULL);
    int ok = activate
        ? size == (ssize_t)sizeof mode10 && !memcmp(message, mode10, sizeof mode10)
        : size == -1 && errno == EAGAIN;
    return mq_close(queue) != 0 || !ok;
}
