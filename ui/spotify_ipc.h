/* SPDX-License-Identifier: GPL-3.0-or-later */
#ifndef DISC_SPOTIFY_IPC_H
#define DISC_SPOTIFY_IPC_H
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

typedef enum { SP_STATUS, SP_PLAY, SP_PAUSE, SP_TOGGLE, SP_NEXT, SP_PREVIOUS, SP_SEEK, SP_VOLUME, SP_LOAD } sp_command;
typedef struct {
    bool connected, active, estimated;
    char phase[33], playback[17], uri[97], title[193], artist[129], album[129];
    uint32_t duration_ms, position_ms;
    unsigned volume;
} sp_status;
typedef struct {
    int fd, stage;
    sp_command command;
    uint64_t deadline;
    char request[128], response[4096], error[48];
    size_t sent, request_len, received;
    bool ok, accepted;
    sp_status status;
} sp_client;

void sp_init(sp_client *client);
void sp_cancel(sp_client *client);
bool sp_busy(const sp_client *client);
/* Never creates files or connects to TCP. All socket operations are nonblocking. */
int sp_begin(sp_client *client, const char *path, sp_command command, uint32_t value, uint64_t now);
/* Load one canonical track URI, acquiring playback locally. Accepted means queued. */
int sp_begin_load(sp_client *client, const char *path, const char *uri, uint64_t now);
/* 0 pending, 1 complete valid response (may be rejected), -1 transport/protocol failure. */
int sp_step(sp_client *client, uint64_t now);
int sp_parse(sp_client *client, const char *json, size_t length);
uint64_t sp_now_ms(void);
#endif
