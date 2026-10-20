/* SPDX-License-Identifier: GPL-3.0-or-later */
#include "spotidisc_host.h"
bool sp_host_can_acquire(const sp_host_state *s) {
    return s && s->ready && s->source_mode == 0 && !s->switch_pending &&
           !s->output_busy && !s->other_receiver_busy;
}
bool sp_host_native_free(bool valid, bool pinned, bool owns_audio) {
    return valid && pinned && !owns_audio;
}

#include <dirent.h>
#include <errno.h>
#include <stdio.h>
#include <string.h>
/* Read-only orphan detection. A helper can outlive mq_ui's exec/restart, so
 * fresh host globals alone cannot establish receiver availability. No signals,
 * pid adoption, or writable marker files. Errors retain exclusion. */
bool sp_host_process_present(const char *proc, const char *argv0) {
    if(!proc || !argv0 || !*argv0 || strlen(argv0) >= 64) return true;
    DIR *dir = opendir(proc);
    if(!dir) return true;
    bool busy = false;
    for(;;) {
        errno = 0;
        struct dirent *entry = readdir(dir);
        if(!entry) { if(errno) busy = true; break; }
        const char *p = entry->d_name;
        if(!*p) continue;
        while(*p >= '0' && *p <= '9') ++p;
        if(*p) continue;
        char path[512], command[64];
        int len = snprintf(path, sizeof path, "%s/%s/cmdline", proc, entry->d_name);
        if(len < 0 || (size_t)len >= sizeof path) { busy = true; break; }
        FILE *file = fopen(path, "rb");
        if(!file) { if(errno == ENOENT) continue; busy = true; break; }
        size_t count = fread(command, 1, sizeof command, file);
        int failed = ferror(file);
        fclose(file);
        if(failed) { busy = true; break; }
        size_t wanted = strlen(argv0);
        if(count > wanted && command[wanted] == '\0' && !memcmp(command, argv0, wanted)) {
            busy = true; break;
        }
    }
    closedir(dir);
    return busy;
}
