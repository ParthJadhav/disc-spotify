/* SPDX-License-Identifier: GPL-3.0-or-later */
/* Spotify artwork worker (spotify_art.h). Compiled into spotify_catalog.c's translation unit (the pinned Makefile
 * lists no new sources), so every file-scope name here carries the sa_ prefix.
 *
 * One detached thread, one job at a time. Per job, all bounded:
 *  1. art_get offset 0 / request_id 0 on a private client pinned to the main client's INFO instance and socket
 *     inode; pending is polled at most 5 Hz with the returned request ID until SA_FETCH_MS. Each exchange sleeps in
 *     poll() on its socket until it can move or its deadline; the wait between pending polls sleeps on a wake pipe that
 *     a submit or cancel pokes, so neither ticks on a fixed timer.
 *  2. ready chunks are taken strictly in order (offset = bytes so far) into one staging buffer of exactly
 *     total_bytes (<= 32 KiB for 64, <= 96 KiB for 300); the parser already checked ID, handle, size, offset,
 *     length and EOF of every chunk.
 *  3. the bytes go to an exclusive 0600 file in a fresh 0700 tmpfs directory (the staging buffer is freed as soon as
 *     they are written, before the decode); under the global decode lock,
 *     art_make_spotify runs the decoder's spotify64/spotify300 mode within SA_DECODE_MS (lock wait included).
 *  4. the exact 42/148/360 BMP is validated, read into the one pixel buffer and turned top-down B,G,R in place, and
 *     every file is removed.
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
#include <poll.h>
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
#define SA_IDLE_US 2000u      /* a socket reported ready that let no step happen: back off this long, never spin */

static pthread_mutex_t sa_mu = PTHREAD_MUTEX_INITIALIZER;
static pthread_cond_t sa_cv = PTHREAD_COND_INITIALIZER;
static bool sa_started, sa_decoding;
static bool sa_closing;                     /* spotify_art_shutdown(): no job is taken any more */
static bool sa_staging;                     /* under sa_mu: the worker's staging directory exists, or is about to */
static int sa_done_fd = -1;                 /* under sa_mu: a shutdown waits here for sa_staging to end */
static spotify_art_job sa_wanted;           /* sa_wanted.serial 0: nothing wanted */
static uint64_t sa_decoding_serial;
static spotify_art_result sa_done;          /* sa_done.serial 0: nothing to take */
static cat_client sa_client;                /* worker thread only */
static int sa_wake[2] = {-1, -1};           /* self-pipe: a submit or cancel ends a pending-poll wait at once */
static bool sa_poked;                       /* under sa_mu: a byte is in sa_wake (at most one) */

/* the image native serves for a job, and the side the decoder makes of it */
static unsigned sa_fetch_size(unsigned size) { return size==64?64u:300u; }
static unsigned sa_side(unsigned size) { return size==64?42u:size==360?360u:148u; }
static uint64_t sa_now(void) { struct timespec t; clock_gettime(CLOCK_MONOTONIC,&t); return (uint64_t)t.tv_sec*1000u+(uint64_t)t.tv_nsec/1000000u; }
static bool sa_current(uint64_t serial) { pthread_mutex_lock(&sa_mu); bool r=sa_wanted.serial==serial; pthread_mutex_unlock(&sa_mu); return r; }
void spotify_art_free(uint8_t *pixels) { free(pixels); }

/* under sa_mu: wake a pending-poll wait (sa_wait); one byte at most, so the pipe never fills */
static void sa_poke(void) {
    if(sa_wake[1]>=0&&!sa_poked) sa_poked=write(sa_wake[1],"",1)==1;
}
/* under sa_mu: take back the poke, so the next wait sleeps again */
static void sa_unpoke(void) {
    char b[8];
    if(sa_poked) { while(read(sa_wake[0],b,sizeof b)>0) {} sa_poked=false; }
}
static int sa_pipe(void) {
    int fd[2];
    if(pipe(fd)) return -1;
    for(int i=0;i<2;i++) if(fcntl(fd[i],F_SETFD,FD_CLOEXEC)||fcntl(fd[i],F_SETFL,O_NONBLOCK)) { close(fd[0]);close(fd[1]);return -1; }
    sa_wake[0]=fd[0];sa_wake[1]=fd[1];
    return 0;
}
/* sleep in poll() until the exchange in flight can move (connected, writable, its reply readable, or the peer gone) or
 * just past its own deadline, where the next step fails it; true when the socket reported ready */
static bool sa_ready(const cat_client *c) {
    uint64_t now=sa_now();
    if(now>=c->deadline) return false;
    struct pollfd p={c->fd,c->stage<3?POLLOUT:POLLIN,0};
    return poll(&p,1,(int)(c->deadline-now)+1)>0;
}
/* one request/reply on the worker's own client (cat_init once per job, sa_worker); the pin is copied from the job each
 * time (a failed exchange unpins the client, as it does the main one). Still bounded only by the exchange's deadline. */
static int sa_exchange(const spotify_art_job *job,cat_command command,uint32_t offset,uint64_t request_id) {
    cat_client *c=&sa_client;
    c->native_pinned=c->art_capable=true;
    snprintf(c->native_instance,sizeof c->native_instance,"%s",job->instance);
    c->native_inode=job->native_inode;c->native_device=job->native_device;
    if(cat_begin_art(c,job->socket,command,job->instance,job->generation,job->epoch,job->image_id,sa_fetch_size(job->size),offset,request_id,sa_now())) return -1;
    for(bool woke=false;;) {
        int stage=c->stage;size_t sent=c->sent,got=c->received;
        int r=cat_step(c,sa_now());
        if(r>0) return 0;
        if(r<0) return -1;
        if(woke&&stage==c->stage&&sent==c->sent&&got==c->received) usleep(SA_IDLE_US);
        woke=sa_ready(c);
    }
}
static bool sa_stale(const char *error) {
    return !strcmp(error,"stale_instance")||!strcmp(error,"stale_catalog")||!strcmp(error,"stale_art");
}
/* sleep ms on the monotonic clock (poll's timeout), waking at once when a submit or cancel supersedes the job; false
 * when superseded. Without a wake pipe it checks every 10 ms instead. */
static bool sa_wait(uint64_t serial,unsigned ms) {
    uint64_t until=sa_now()+ms;
    for(;;) {
        pthread_mutex_lock(&sa_mu);
        sa_unpoke();
        bool current=sa_wanted.serial==serial;
        pthread_mutex_unlock(&sa_mu);
        if(!current) return false;
        uint64_t now=sa_now();
        if(now>=until) return true;
        unsigned left=(unsigned)(until-now);
        if(sa_wake[0]<0) { usleep((left<10?left:10)*1000u);continue; }
        struct pollfd p={sa_wake[0],POLLIN,0};
        poll(&p,1,(int)left);   /* a poke, EINTR or the time: the loop decides */
    }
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
/* 54-byte header + bottom-up rows padded to 4 bytes, exactly as art_bmp_valid admitted -> top-down B,G,R. The rows are
 * read straight into the result (stride*side bytes: side*side*3 for 148 and 360, 84 more for 42), reversed in place and
 * then packed, so a 360 px cover costs one 380 KiB buffer instead of a file copy beside it. */
static uint8_t *sa_read_bmp(const char *path,unsigned side) {
    size_t row=(size_t)side*3, stride=(row+3)&~(size_t)3, body=stride*side;
    uint8_t swap[360*3];
    if(side>360) return NULL;
    int fd=open(path,O_RDONLY|O_CLOEXEC|O_NOFOLLOW);
    if(fd<0) return NULL;
    struct stat st; uint8_t *pixels=NULL;
    if(fstat(fd,&st)||!S_ISREG(st.st_mode)||(size_t)st.st_size!=54+body||!(pixels=malloc(body))) goto done;
    for(size_t got=0;got<body;) {
        ssize_t n=pread(fd,pixels+got,body-got,(off_t)(54+got));
        if(n<0&&errno==EINTR) continue;
        if(n<=0) { free(pixels);pixels=NULL;goto done; }
        got+=(size_t)n;
    }
    for(unsigned y=0;y<side/2;y++) {
        uint8_t *a=pixels+(size_t)y*stride, *b=pixels+(size_t)(side-1-y)*stride;
        memcpy(swap,a,row);memcpy(a,b,row);memcpy(b,swap,row);
    }
    if(stride!=row) for(unsigned y=1;y<side;y++) memmove(pixels+(size_t)y*row,pixels+(size_t)y*stride,row);
done:
    close(fd);return pixels;
}
/* the stage is gone: tell a shutdown that waits for it */
static void sa_unstaged(void) {
    pthread_mutex_lock(&sa_mu);
    sa_staging=false;
    if(sa_done_fd>=0) { ssize_t n=write(sa_done_fd,"",1);(void)n; }
    pthread_mutex_unlock(&sa_mu);
}
/* takes bytes (freed once written, so they never sit in RAM beside the decoder) */
static int sa_decode(const spotify_art_job *job,uint8_t *bytes,uint32_t total,uint8_t **pixels) {
    unsigned side=sa_side(job->size);
    char dir[160], input[192], bmp[192];
    snprintf(dir,sizeof dir,"%s/.disc-spotify-art-XXXXXX",SPOTIFY_ART_STAGE);
    /* the mark is made with the check, so a shutdown either finds it or no stage is made at all */
    pthread_mutex_lock(&sa_mu);
    bool staging=sa_staging=sa_wanted.serial==job->serial;
    pthread_mutex_unlock(&sa_mu);
    if(!staging) { free(bytes);return SPOTIFY_ART_STALE; }
    if(!mkdtemp(dir)) { free(bytes);sa_unstaged();return SPOTIFY_ART_FAILED; }
    snprintf(input,sizeof input,"%s/in",dir);snprintf(bmp,sizeof bmp,"%s/s.bmp",dir);
    int status=SPOTIFY_ART_FAILED;
    int fd=open(input,O_WRONLY|O_CREAT|O_EXCL|O_NOFOLLOW|O_CLOEXEC,0600);
    if(fd<0) { free(bytes);goto clean; }
    bool written=true;
    for(uint32_t at=0;at<total;) {
        ssize_t n=write(fd,bytes+at,total-at);
        if(n<0&&errno==EINTR) continue;
        if(n<=0) { written=false;break; }
        at+=(uint32_t)n;
    }
    free(bytes);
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
    sa_unstaged();
    return status;
}
static void *sa_worker(void *unused) {
    (void)unused;
    for(;;) {
        pthread_mutex_lock(&sa_mu);
        while(!sa_wanted.serial) pthread_cond_wait(&sa_cv,&sa_mu);
        spotify_art_job job=sa_wanted;
        sa_unpoke();                                    /* this job's own submit: only a later one may end a wait */
        pthread_mutex_unlock(&sa_mu);
        spotify_art_result result={job.serial,SPOTIFY_ART_FAILED,sa_side(job.size),NULL};
        uint8_t *bytes=NULL;uint32_t total=0;
        cat_init(&sa_client);
        result.status=sa_fetch(&job,&bytes,&total);
        if(result.status==SPOTIFY_ART_DONE) result.status=sa_decode(&job,bytes,total,&result.pixels);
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
    if(sa_closing) { pthread_mutex_unlock(&sa_mu);return false; }
    if(sa_decoding&&sa_decoding_serial!=job->serial) art_spotify_cancel();
    sa_wanted=*job;
    if(!sa_started) {
        pthread_t thread;pthread_attr_t attr;
        if(sa_wake[0]<0) sa_pipe();                 /* none: sa_wait falls back to 10 ms checks */
        if(!pthread_attr_init(&attr)) {
            pthread_attr_setdetachstate(&attr,PTHREAD_CREATE_DETACHED);
            pthread_attr_setstacksize(&attr,128*1024);
            sa_started=!pthread_create(&thread,&attr,sa_worker,NULL);
            pthread_attr_destroy(&attr);
        }
        if(!sa_started) sa_wanted.serial=0;
    }
    bool ok=sa_started;
    sa_poke();
    pthread_cond_signal(&sa_cv);
    pthread_mutex_unlock(&sa_mu);
    return ok;
}
void spotify_art_cancel(void) {
    pthread_mutex_lock(&sa_mu);
    sa_wanted.serial=0;
    if(sa_decoding) art_spotify_cancel();
    sa_poke();
    free(sa_done.pixels);memset(&sa_done,0,sizeof sa_done);
    pthread_mutex_unlock(&sa_mu);
}
/* Only a stage is waited for: a transfer holds nothing that outlives the process, and once cancelled it is never staged.
 * The wait is one poll() on a pipe the worker writes: its timeout is monotonic, where a condition variable's would
 * follow the wall clock, which steps when NTP first sets it. */
bool spotify_art_shutdown(unsigned ms) {
    uint64_t until=sa_now()+ms;
    int fd[2]={-1,-1};
    spotify_art_cancel();
    pthread_mutex_lock(&sa_mu);
    sa_closing=true;
    if(sa_staging&&!pipe(fd)) sa_done_fd=fd[1];
    bool staging=sa_staging;
    pthread_mutex_unlock(&sa_mu);
    for(uint64_t now;staging&&(now=sa_now())<until;) {
        struct pollfd p={fd[0],POLLIN,0};
        unsigned left=(unsigned)(until-now);
        poll(&p,1,(int)(fd[0]>=0||left<10?left:10));   /* no pipe: look every 10 ms (poll skips fd -1) */
        pthread_mutex_lock(&sa_mu);staging=sa_staging;pthread_mutex_unlock(&sa_mu);
    }
    pthread_mutex_lock(&sa_mu);sa_done_fd=-1;pthread_mutex_unlock(&sa_mu);
    if(fd[0]>=0) { close(fd[0]);close(fd[1]); }
    return !staging;
}
bool spotify_art_take(spotify_art_result *out) {
    pthread_mutex_lock(&sa_mu);
    bool got=sa_done.serial!=0;
    if(got) { *out=sa_done;memset(&sa_done,0,sizeof sa_done); }
    pthread_mutex_unlock(&sa_mu);
    return got;
}
