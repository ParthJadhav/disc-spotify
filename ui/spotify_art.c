/* SPDX-License-Identifier: GPL-3.0-or-later */
/* Spotify artwork worker (spotify_art.h). Compiled into spotify_catalog.c's translation unit (the pinned Makefile
 * lists no new sources), so every file-scope name here carries the sa_ prefix.
 *
 * One detached thread, one job at a time. Per job, all bounded:
 *  1. art_get offset 0 / request_id 0 on a private client pinned to the main client's INFO instance and socket
 *     inode; pending is polled at most 5 Hz with the returned request ID until SA_FETCH_MS.
 *  2. ready chunks are taken strictly in order (offset = bytes so far) into one staging buffer of exactly
 *     total_bytes (<= 32 KiB for 64, <= 96 KiB for 300); the parser already checked ID, handle, size, offset,
 *     length and EOF of every chunk.
 *  3. the bytes go to an exclusive 0600 file in a fresh 0700 tmpfs directory; under the global decode lock,
 *     art_make_spotify runs the decoder's spotify64/spotify300 mode within SA_DECODE_MS (lock wait included).
 *  4. the exact 42/148/360 BMP is validated, read as top-down B,G,R rows, and every file is removed.
 * Size 360 fetches the same 300 px image as size 300 and decodes it to 360 px (spotify360) for the full-circle cover.
 * A newer submit or a cancel stops the transfer (one art_cancel for a known request ID) or kills the decoder.
 * Failures are reported once; nothing is retried here. No URL, provider ID or byte is logged. */
#include "spotify_art.h"
#ifndef SPOTIFY_ART_STAGE
#define SPOTIFY_ART_STAGE "/tmp"   /* tmpfs on the DISC; host tests point it at a private directory */
#endif
#include "catalog_ipc.h"
#include "art.h"
#include <errno.h>
#include <fcntl.h>
#include <pthread.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <time.h>
#include <unistd.h>

void ui_decode_lock(void);
void ui_decode_unlock(void);

#define SA_FETCH_MS 8000u     /* native's own download budget is 5 s; then at most 32 chunk exchanges */
#define SA_DECODE_MS 3000u    /* includes waiting for the shared decode lock */
#define SA_POLL_MS 200u       /* pending polls at most 5 Hz */

static pthread_mutex_t sa_mu = PTHREAD_MUTEX_INITIALIZER;
static pthread_cond_t sa_cv = PTHREAD_COND_INITIALIZER;
static bool sa_started, sa_decoding;
static spotify_art_job sa_wanted;           /* sa_wanted.serial 0: nothing wanted */
static uint64_t sa_decoding_serial;
static spotify_art_result sa_done;          /* sa_done.serial 0: nothing to take */
static cat_client sa_client;                /* worker thread only */

/* the image native serves for a job, and the side the decoder makes of it */
static unsigned sa_fetch_size(unsigned size) { return size==64?64u:300u; }
static unsigned sa_side(unsigned size) { return size==64?42u:size==360?360u:148u; }
static uint64_t sa_now(void) { struct timespec t; clock_gettime(CLOCK_MONOTONIC,&t); return (uint64_t)t.tv_sec*1000u+(uint64_t)t.tv_nsec/1000000u; }
static bool sa_current(uint64_t serial) { pthread_mutex_lock(&sa_mu); bool r=sa_wanted.serial==serial; pthread_mutex_unlock(&sa_mu); return r; }
void spotify_art_free(uint8_t *pixels) { free(pixels); }

/* one request/reply on the worker's own client; the pin is copied from the job each time (a failed
 * exchange unpins the client, as it does the main one) */
static int sa_exchange(const spotify_art_job *job,cat_command command,uint32_t offset,uint64_t request_id) {
    cat_client *c=&sa_client;
    cat_init(c);
    c->native_pinned=c->art_capable=true;
    snprintf(c->native_instance,sizeof c->native_instance,"%s",job->instance);
    c->native_inode=job->native_inode;c->native_device=job->native_device;
    if(cat_begin_art(c,job->socket,command,job->instance,job->generation,job->epoch,job->image_id,sa_fetch_size(job->size),offset,request_id,sa_now())) return -1;
    for(;;) {
        int r=cat_step(c,sa_now());
        if(r>0) return 0;
        if(r<0) return -1;
        usleep(2000);
    }
}
static bool sa_stale(const char *error) {
    return !strcmp(error,"stale_instance")||!strcmp(error,"stale_catalog")||!strcmp(error,"stale_art");
}
/* sleep up to ms, waking early when the job is superseded; false when superseded */
static bool sa_wait(uint64_t serial,unsigned ms) {
    for(unsigned waited=0;waited<ms;waited+=10) { if(!sa_current(serial)) return false; usleep(10000); }
    return sa_current(serial);
}
static int sa_fetch(const spotify_art_job *job,uint8_t **out,uint32_t *out_total) {
    uint32_t cap=job->size==64?32768u:98304u, total=0, received=0;
    uint64_t id=0, deadline=sa_now()+SA_FETCH_MS;
    uint8_t *staging=NULL;
    int status=SPOTIFY_ART_FAILED;
    for(;;) {
        if(!sa_current(job->serial)) { status=SPOTIFY_ART_STALE;goto abandon; }
        if(sa_now()>=deadline) goto abandon;
        if(sa_exchange(job,CAT_ART_GET,received,id)) goto abandon;
        const cat_client *c=&sa_client;const cat_art_reply *a=&c->art_reply;
        if(!c->ok) { status=sa_stale(c->error)?SPOTIFY_ART_STALE:SPOTIFY_ART_FAILED;goto abandon; }
        id=a->request_id;
        if(a->phase==CAT_ART_PENDING) {
            if(received) goto abandon;                      /* a transfer never returns to pending */
            if(!sa_wait(job->serial,SA_POLL_MS)) { status=SPOTIFY_ART_STALE;goto abandon; }
            continue;
        }
        if(a->phase!=CAT_ART_READY) goto abandon;
        if(!staging) {
            if(a->total>cap) goto abandon;
            total=a->total;staging=malloc(total);
            if(!staging) goto abandon;
        } else if(a->total!=total) goto abandon;
        if(a->offset!=received||a->length>total-received) goto abandon;
        memcpy(staging+received,a->data,a->length);received+=a->length;
        if(a->eof) {
            if(received!=total) goto abandon;
            *out=staging;*out_total=total;return SPOTIFY_ART_DONE;   /* native released the transfer at EOF */
        }
    }
abandon:
    /* one cancel for a transfer native may still hold; its reply does not matter */
    if(id) sa_exchange(job,CAT_ART_CANCEL,0,id);
    free(staging);
    return status;
}
/* 54-byte header + bottom-up rows padded to 4 bytes, exactly as art_bmp_valid admitted -> top-down B,G,R */
static uint8_t *sa_read_bmp(const char *path,unsigned side) {
    size_t stride=((size_t)side*3+3)&~(size_t)3, size=54+stride*side;
    int fd=open(path,O_RDONLY|O_CLOEXEC|O_NOFOLLOW);
    if(fd<0) return NULL;
    struct stat st; uint8_t *file=NULL, *pixels=NULL;
    if(fstat(fd,&st)||!S_ISREG(st.st_mode)||(size_t)st.st_size!=size||!(file=malloc(size))) goto done;
    for(size_t got=0;got<size;) {
        ssize_t n=read(fd,file+got,size-got);
        if(n<0&&errno==EINTR) continue;
        if(n<=0) goto done;
        got+=(size_t)n;
    }
    if(!(pixels=malloc((size_t)side*side*3))) goto done;
    for(unsigned y=0;y<side;y++) memcpy(pixels+(size_t)y*side*3,file+54+(size_t)(side-1-y)*stride,(size_t)side*3);
done:
    free(file);close(fd);return pixels;
}
static int sa_decode(const spotify_art_job *job,const uint8_t *bytes,uint32_t total,uint8_t **pixels) {
    unsigned side=sa_side(job->size);
    char dir[160], input[192], bmp[192];
    snprintf(dir,sizeof dir,"%s/.disc-spotify-art-XXXXXX",SPOTIFY_ART_STAGE);
    if(!mkdtemp(dir)) return SPOTIFY_ART_FAILED;
    snprintf(input,sizeof input,"%s/in",dir);snprintf(bmp,sizeof bmp,"%s/s.bmp",dir);
    int status=SPOTIFY_ART_FAILED;
    int fd=open(input,O_WRONLY|O_CREAT|O_EXCL|O_NOFOLLOW|O_CLOEXEC,0600);
    if(fd<0) goto clean;
    bool written=true;
    for(uint32_t at=0;at<total;) {
        ssize_t n=write(fd,bytes+at,total-at);
        if(n<0&&errno==EINTR) continue;
        if(n<=0) { written=false;break; }
        at+=(uint32_t)n;
    }
    if(close(fd)||!written) goto clean;
    uint64_t deadline=sa_now()+SA_DECODE_MS;
    /* the token is taken with the decoding mark, so a cancel from here on reaches this decode */
    pthread_mutex_lock(&sa_mu);
    bool wanted=sa_wanted.serial==job->serial;
    unsigned gen0=art_spotify_gen();
    sa_decoding=wanted;sa_decoding_serial=job->serial;
    pthread_mutex_unlock(&sa_mu);
    if(!wanted) { status=SPOTIFY_ART_STALE;goto clean; }
    ui_decode_lock();
    int rc=sa_now()<deadline?art_make_spotify(input,dir,(int)job->size,(int64_t)deadline,gen0):-1;
    ui_decode_unlock();
    pthread_mutex_lock(&sa_mu);sa_decoding=false;pthread_mutex_unlock(&sa_mu);
    if(rc==-2) { status=SPOTIFY_ART_STALE;goto clean; }
    if(rc==0&&art_bmp_valid(bmp,(int)side)&&(*pixels=sa_read_bmp(bmp,side))) status=SPOTIFY_ART_DONE;
clean:
    unlink(bmp);unlink(input);rmdir(dir);
    return status;
}
static void *sa_worker(void *unused) {
    (void)unused;
    for(;;) {
        pthread_mutex_lock(&sa_mu);
        while(!sa_wanted.serial) pthread_cond_wait(&sa_cv,&sa_mu);
        spotify_art_job job=sa_wanted;
        pthread_mutex_unlock(&sa_mu);
        spotify_art_result result={job.serial,SPOTIFY_ART_FAILED,sa_side(job.size),NULL};
        uint8_t *bytes=NULL;uint32_t total=0;
        result.status=sa_fetch(&job,&bytes,&total);
        if(result.status==SPOTIFY_ART_DONE) { result.status=sa_decode(&job,bytes,total,&result.pixels);free(bytes); }
        pthread_mutex_lock(&sa_mu);
        if(sa_wanted.serial==job.serial) {
            sa_wanted.serial=0;
            free(sa_done.pixels);sa_done=result;
        } else free(result.pixels);                     /* superseded: a newer job (or none) is wanted */
        pthread_mutex_unlock(&sa_mu);
    }
    return NULL;
}
bool spotify_art_submit(const spotify_art_job *job) {
    if(!job||!job->serial) return false;
    pthread_mutex_lock(&sa_mu);
    if(sa_decoding&&sa_decoding_serial!=job->serial) art_spotify_cancel();
    sa_wanted=*job;
    if(!sa_started) {
        pthread_t thread;pthread_attr_t attr;
        if(!pthread_attr_init(&attr)) {
            pthread_attr_setdetachstate(&attr,PTHREAD_CREATE_DETACHED);
            pthread_attr_setstacksize(&attr,128*1024);
            sa_started=!pthread_create(&thread,&attr,sa_worker,NULL);
            pthread_attr_destroy(&attr);
        }
        if(!sa_started) sa_wanted.serial=0;
    }
    bool ok=sa_started;
    pthread_cond_signal(&sa_cv);
    pthread_mutex_unlock(&sa_mu);
    return ok;
}
void spotify_art_cancel(void) {
    pthread_mutex_lock(&sa_mu);
    sa_wanted.serial=0;
    if(sa_decoding) art_spotify_cancel();
    free(sa_done.pixels);memset(&sa_done,0,sizeof sa_done);
    pthread_mutex_unlock(&sa_mu);
}
bool spotify_art_take(spotify_art_result *out) {
    pthread_mutex_lock(&sa_mu);
    bool got=sa_done.serial!=0;
    if(got) { *out=sa_done;memset(&sa_done,0,sizeof sa_done); }
    pthread_mutex_unlock(&sa_mu);
    return got;
}
