/* Combined app OTA. No archive extraction, shell, network, flashing or USB I/O.
 * Crypto is delegated to the stock OpenSSL P-256/SHA-256 verifier, as in diskOS.
 * All published state is one fsync+rename record; executables are never replaced.
 */
#define _GNU_SOURCE
#include <sys/types.h>
#include <sys/stat.h>
#include <sys/statvfs.h>
#ifdef __linux__
#include <sys/vfs.h>
#endif
#include <sys/file.h>
#include <sys/wait.h>
#include <sys/mount.h>
#include <sched.h>
#include <fcntl.h>
#include <unistd.h>
#include <dirent.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <errno.h>
#include <signal.h>
#include <ctype.h>
#ifndef DISC_ROOT
#define DISC_ROOT ""
#endif
#ifndef OPENSSL
#define OPENSSL "/usr/bin/openssl"
#endif
#ifndef SHA256SUM
#define SHA256SUM "/usr/bin/sha256sum"
#endif
#define DATA DISC_ROOT "/usr/data/disc-spotify"
#define APP DATA "/app"
#define PENDING DATA "/updates/pending/disc-spotify-update.dspu"
#define STAGE APP "/.install"
#define STATE DATA "/active"
#define STATE_FORMAT DATA "/state-format"
#define SELECTION DISC_ROOT "/tmp/.disc_spotify_selection"
#define LINK DISC_ROOT "/tmp/disc-spotify-app"
#define TRUST DISC_ROOT "/etc/disc-spotify-update"
#define MAX_PAYLOAD (96U*1024*1024)
/* Additional UBIFS headroom: max(8 MiB, 1/16 of signed peak install bytes). */
#define MIN_RESERVE (8U*1024*1024)
#define COMPAT "disc-spotify-v2-fiio257-mipsel"
static const char *names[] = {"mq_ui", "disc-resident-service", "disc-audio", "diskos-artdec"};
struct manifest { char version[33], hash[4][65]; unsigned epoch, base, space, size[4]; };
struct state { char version[33], previous[33]; unsigned highest, attempts, healthy; };
#ifdef __APPLE__
#define st_mtim st_mtimespec
#define st_ctim st_ctimespec
#endif
static int logfd = -1;
static unsigned base_epoch;
static int publication_uncertain;
static int verification_rollback;
static int state_format_ready;
static void log_event(const char *event) {
    struct stat s;
    if (logfd < 0) return;
    if (!fstat(logfd, &s) && s.st_size > 16000) { if (ftruncate(logfd, 0)) return; }
    /* Only fixed public codes, never paths, payload, keys or account data. */
    dprintf(logfd, "update: %s\n", event);
}
static void die(const char *event) { log_event(event); fprintf(stderr, "disc-update: %s\n", event); exit(1); }
static void path(char *out, size_t cap, const char *dir, const char *name) {
    if (snprintf(out, cap, "%s/%s", dir, name) >= (int)cap) die("PATH_REFUSED");
}
static int regular(const char *p, off_t max) {
    struct stat s;
    return !lstat(p, &s) && S_ISREG(s.st_mode) && s.st_uid == geteuid() &&
           !(s.st_mode & 0022) && s.st_size >= 0 && s.st_size <= max;
}
static void directory(const char *p) {
    struct stat s;
    if (mkdir(p, 0700) && errno != EEXIST) die("DIRECTORY_CREATE_FAILED");
    if (lstat(p, &s) || !S_ISDIR(s.st_mode) || s.st_uid != geteuid() || (s.st_mode & 0077)) die("DIRECTORY_REFUSED");
}
static int sync_dir(const char *p) {
    int fd = open(p, O_RDONLY|O_DIRECTORY|O_NOFOLLOW);
    if (fd < 0) return 0;
    int ok = !fsync(fd); if (close(fd)) ok = 0;
    return ok;
}
static void flush_dir(const char *p) { if (!sync_dir(p)) die("DIRECTORY_SYNC_FAILED"); }
static int write_all(int fd, const void *buf, size_t n) {
    const char *p = buf;
    while (n) { ssize_t w = write(fd, p, n); if (w < 0 && errno == EINTR) continue;
        if (w <= 0) return 0;
        p += w; n -= (size_t)w; }
    return 1;
}
static int try_atomic_text(const char *p, const char *text, const char *parent) {
    char temp[512];
    if (snprintf(temp, sizeof temp, "%s.new", p) >= (int)sizeof temp) return 0;
    if (unlink(temp) && errno != ENOENT) return 0;
    int fd = open(temp, O_WRONLY|O_CREAT|O_EXCL|O_NOFOLLOW, 0600);
    if (fd < 0) return 0;
    int ok = write_all(fd, text, strlen(text)) && !fsync(fd);
    if (close(fd)) ok = 0;
    if (ok) ok = !rename(temp, p);
#if defined(DISC_TEST_STATE_SYNC) || defined(DISC_TEST_STATE_RESTORE)
    if (ok && !strcmp(p, STATE)) return 0;
#endif
    if (ok) ok = sync_dir(parent);
    if (!ok) unlink(temp);
    return ok;
}
static void atomic_text(const char *p, const char *text, const char *parent) {
    if (!try_atomic_text(p, text, parent)) die("PUBLICATION_FAILED");
}
/* 1 valid text, 0 malformed text, -1 I/O/metadata failure. */
static int read_text_status(const char *p, char *buf, size_t cap) {
    struct stat st;if(lstat(p,&st))return -1;
    if(!S_ISREG(st.st_mode) || st.st_uid!=geteuid() || (st.st_mode&0022) ||
       st.st_size<0 || (uint64_t)st.st_size>=cap)return 0;
    int fd = open(p, O_RDONLY|O_NOFOLLOW); if (fd < 0) return -1;
    size_t n=0;int ok=1;
    while(n<cap) {
        ssize_t got=read(fd,buf+n,cap-n);
        if(got<0 && errno==EINTR)continue;
        if(got<=0){if(got<0)ok=0;break;}
        n+=(size_t)got;
    }
    if(close(fd) || !ok || n!=(size_t)st.st_size)return -1;
    if (!n || n >= cap) return 0;
    for (size_t i=0; i<n; i++) if (buf[i] != '\n' && (buf[i]<32 || buf[i]>126)) return 0;
    buf[n] = 0; return buf[n-1] == '\n';
}
static int read_text(const char *p, char *buf, size_t cap) {
    return read_text_status(p,buf,cap)==1;
}
static int version_ok(const char *v) {
    size_t n = strlen(v); if (!n || n>32 || !isalnum((unsigned char)v[0])) return 0;
    for (size_t i=0; i<n; i++) if (!isalnum((unsigned char)v[i]) && v[i]!='.' && v[i]!='-' && v[i]!='_') return 0;
    return strcmp(v, "baseline") != 0;
}
static int number(const char *v, unsigned *n) {
    size_t l = strlen(v); if (!l || l>9 || (l>1 && *v=='0')) return 0;
    for (size_t i=0; i<l; i++) if (!isdigit((unsigned char)v[i])) return 0;
    *n = (unsigned)strtoul(v, NULL, 10); return 1;
}
/* Canonical ordered KEY=VALUE schema: unknown, duplicate and missing fields fail. */
static char *field(char **cursor, const char *key) {
    char *line = *cursor, *end = strchr(line, '\n'); size_t n = strlen(key);
    if (!end || strncmp(line, key, n) || line[n]!='=' || end<=line+n+1) return NULL;
    *end=0; *cursor=end+1; return line+n+1;
}
static int parse_manifest(const char *dir, struct manifest *m) {
    char file[512], buf[2048], *p=buf, *v;
    path(file, sizeof file, dir, "manifest");
    int text=read_text_status(file,buf,sizeof buf);if(text!=1)return text<0 ? -2 : 0;
    if (!(v=field(&p,"format")) || strcmp(v,"dspu-1")) return 0;
    if (!(v=field(&p,"version")) || !version_ok(v)) return 0;
    strcpy(m->version,v);
    if (!(v=field(&p,"epoch")) || !number(v,&m->epoch) || !m->epoch) return 0;
    if (!(v=field(&p,"compat"))) return 0;
    int compatible = !strcmp(v,COMPAT);
    if (!(v=field(&p,"min_base")) || !number(v,&m->base) || m->base>1) return 0;
    if (!(v=field(&p,"required_free")) || !number(v,&m->space) || m->space>MAX_PAYLOAD*2) return 0;
    uint64_t total=0;
    for (int i=0; i<4; i++) {
        char key[80]; snprintf(key,sizeof key,"%s.size",names[i]);
        if (!(v=field(&p,key)) || !number(v,&m->size[i]) || m->size[i]<20 || m->size[i]>MAX_PAYLOAD) return 0;
        total+=m->size[i];
        snprintf(key,sizeof key,"%s.sha256",names[i]);
        if (!(v=field(&p,key)) || strlen(v)!=64 || strspn(v,"0123456789abcdef")!=64) return 0;
        strcpy(m->hash[i],v);
    }
    return !*p && total<=MAX_PAYLOAD && m->space>=total+65536 ? (compatible ? 1 : -1) : 0;
}
/* Fixed argv, no shell. Child has its own 15s deadline; S97 bounds the process group. */
enum result { RUN_ERROR=-1, RUN_REJECT=0, RUN_OK=1 };
static enum result run(char *const argv[], char *output, size_t cap) {
    int pipefd[2]; if (pipe(pipefd)) return RUN_ERROR;
    pid_t pid=fork(); if (pid<0) {close(pipefd[0]);close(pipefd[1]);return RUN_ERROR;}
    if (!pid) {
        alarm(15); if(dup2(pipefd[1], STDOUT_FILENO)<0) _exit(127);
        int null=open("/dev/null",O_WRONLY); if(null>=0) dup2(null,STDERR_FILENO);
        close(pipefd[0]); close(pipefd[1]);
        char *env[]={"PATH=/usr/bin:/bin", "LC_ALL=C", "OPENSSL_CONF=/dev/null", NULL};
        execve(argv[0],argv,env); _exit(127);
    }
    close(pipefd[1]); size_t n=0; char buf[256]; ssize_t count; int ok=1;
    for(;;) {
        count=read(pipefd[0],buf,sizeof buf);
        if(count<0 && errno==EINTR)continue;
        if(count<=0){if(count<0)ok=0;break;}
        if(output) {
            if(n+(size_t)count>=cap)ok=0;
            else {memcpy(output+n,buf,(size_t)count); n+=(size_t)count;}
        }
    }
    close(pipefd[0]); if(output) output[n]=0;
    int status; while(waitpid(pid,&status,0)<0) if(errno!=EINTR) return RUN_ERROR;
    if(!ok || !WIFEXITED(status))return RUN_ERROR;
    if(WEXITSTATUS(status)==0)return RUN_OK;
    /* OpenSSL 1.1.1f also exits 1 for load/read/allocation errors. Only its
     * exact cryptographic mismatch message is a deterministic rejection. */
    return WEXITSTATUS(status)==1 && output && n==sizeof "Verification Failure\n"-1 &&
           !memcmp(output,"Verification Failure\n",sizeof "Verification Failure\n"-1) ? RUN_REJECT : RUN_ERROR;
}
static int pem_entry(const struct dirent *e) {
    size_t n=strlen(e->d_name);return n>=5 && !strcmp(e->d_name+n-4,".pem");
}
/* A sorted digest vector includes key names and contents; no clock or mutable
 * userdata trust cache. These are the same (at most eight) keys used below. */
static int trust_digest(char *out, size_t cap, int metadata) {
    struct dirent **entries;int n=scandir(TRUST "/keys",&entries,pem_entry,alphasort);
    if(n<0){if(metadata)snprintf(out,cap,"unavailable");return metadata;}
    int ok=n<=8;size_t used=0;
    for(int i=0;i<n;i++) {
        if(ok) {
            char key[512],hash[1024];path(key,sizeof key,TRUST "/keys",entries[i]->d_name);
            char *args[]={SHA256SUM,key,NULL};struct stat st;
            if(metadata) {
                if(lstat(key,&st))snprintf(hash,sizeof hash,"unavailable");
                else snprintf(hash,sizeof hash,"%llu:%llu:%u:%u:%lld:%lld:%ld:%lld:%ld",
                              (unsigned long long)st.st_dev,(unsigned long long)st.st_ino,
                              (unsigned)st.st_mode,(unsigned)st.st_uid,(long long)st.st_size,
                              (long long)st.st_mtim.tv_sec,st.st_mtim.tv_nsec,(long long)st.st_ctim.tv_sec,st.st_ctim.tv_nsec);
            } else if(!regular(key,4096) || run(args,hash,sizeof hash)!=RUN_OK || strlen(hash)<65 || hash[64]!=' ')ok=0;
            if(ok) {
                if(!metadata)hash[64]=0;
                int len=snprintf(out+used,cap-used,"%s:%s;",hash,entries[i]->d_name);
                if(len<0 || (size_t)len>=cap-used)ok=0;else used+=(size_t)len;
            }
        }
        free(entries[i]);
    }
    free(entries);
    if(metadata && !ok){snprintf(out,cap,"unavailable");return 1;}
    if(ok)out[used]=0;
    return ok;
}
static enum result signature_ok(const char *dir) {
    char sig[512], man[512], key[512];
    path(sig,sizeof sig,dir,"signature"); path(man,sizeof man,dir,"manifest");
    if(!regular(sig,128)) return RUN_ERROR;
    /* At most eight provisioned public keys, all in read-only rootfs. */
    struct dirent **entries;int n=scandir(TRUST "/keys",&entries,pem_entry,alphasort);
    if(n<0)return RUN_ERROR;
    enum result result=n>0 && n<=8 ? RUN_REJECT : RUN_ERROR;
    for(int i=0;i<n;i++) {
        if(n<=8 && result!=RUN_OK) {
            path(key,sizeof key,TRUST "/keys",entries[i]->d_name);
            char *args[]={OPENSSL,"dgst","-sha256","-verify",key,"-signature",sig,man,NULL};
            char output[128];
            enum result r=regular(key,4096) ? run(args,output,sizeof output) : RUN_ERROR;
            if(r!=RUN_REJECT)result=r;
        }
        free(entries[i]);
    }
    free(entries);return result;
}
static enum result hash_ok(const char *file, unsigned size, const char *hash) {
    struct stat s; unsigned char elf[20];
    if(lstat(file,&s))return errno==ENOENT ? RUN_REJECT : RUN_ERROR;
    if(!S_ISREG(s.st_mode) || s.st_uid!=geteuid() || (s.st_mode&0022) || s.st_size!=size)return RUN_REJECT;
    int fd=open(file,O_RDONLY|O_NOFOLLOW); if(fd<0) return RUN_ERROR;
    ssize_t n;do {n=read(fd,elf,sizeof elf);}while(n<0 && errno==EINTR);
    int closed=close(fd);
    if(n<0 || closed)return RUN_ERROR;
    if(n!=20 || memcmp(elf,"\177ELF\1\1",6) || elf[18]!=8 || elf[19]!=0) return RUN_REJECT;
    char out[1024]; char *args[]={SHA256SUM,(char *)file,NULL};
    if(run(args,out,sizeof out)!=RUN_OK || strlen(out)<65 || out[64]!=' ' ||
       strspn(out,"0123456789abcdef")!=64)return RUN_ERROR;
    return !strncmp(out,hash,64) ? RUN_OK : RUN_REJECT;
}
static enum result bundle_directory(const char *dir) {
    struct stat s;
    if(lstat(dir,&s))return errno==ENOENT ? RUN_REJECT : RUN_ERROR;
    if(!S_ISDIR(s.st_mode) || s.st_uid!=geteuid() || (s.st_mode&0077))return RUN_REJECT;
    return RUN_OK;
}
static enum result bundle_ok(const char *dir, struct manifest *m) {
    enum result check=bundle_directory(dir);if(check!=RUN_OK)return check;
    int parsed=parse_manifest(dir,m);
    if(parsed==-2)return RUN_ERROR;
    if(parsed!=1 || m->epoch<=base_epoch)return RUN_REJECT;
    enum result result=signature_ok(dir);if(result!=RUN_OK)return result;
    for(int i=0;i<4;i++) {
        char file[512];path(file,sizeof file,dir,names[i]);
        result=hash_ok(file,m->size[i],m->hash[i]);if(result!=RUN_OK)return result;
    }
    return RUN_OK;
}
static void state_text(const struct state *s, char *buf, size_t cap) {
    snprintf(buf,cap,"version=%s\nprevious=%s\nhighest=%u\nattempts=%u\nhealthy=%u\n",
             s->version,s->previous,s->highest,s->attempts,s->healthy);
}
static void load_state(struct state *s) {
    strcpy(s->version,"baseline");strcpy(s->previous,"baseline");s->highest=base_epoch;s->attempts=s->healthy=0;
    char marker[16];errno=0;int marked=read_text_status(STATE_FORMAT,marker,sizeof marker);
    if(marked!=1 && !(marked<0 && errno==ENOENT)){publication_uncertain=1;log_event("STATE_FORMAT_FAILED");}
    if(marked==1 && strcmp(marker,"2\n"))die("STATE_FORMAT_REFUSED");
    state_format_ready=marked==1;
    struct stat st; if(lstat(STATE,&st)) {
        if(errno!=ENOENT)die("STATE_READ_FAILED");
        if(!state_format_ready && !publication_uncertain) {
            state_format_ready=try_atomic_text(STATE_FORMAT,"2\n",DATA);
            if(!state_format_ready){publication_uncertain=1;log_event("STATE_FORMAT_FAILED");}
        }
        return;
    }
    char buf[512], *p=buf, *v;
    if(!read_text(STATE,buf,sizeof buf)) die("STATE_REFUSED");
    int inline_format=strncmp(p,"format=",7)==0;
    int old_format=!inline_format && !state_format_ready && !publication_uncertain;
    if(inline_format && (!(v=field(&p,"format")) || strcmp(v,"2")))die("STATE_REFUSED");
    if(!(v=field(&p,"version")) || (strcmp(v,"baseline") && !version_ok(v))) die("STATE_REFUSED");
    strcpy(s->version,v);
    if(!(v=field(&p,"previous")) || (strcmp(v,"baseline") && !version_ok(v))) die("STATE_REFUSED");
    strcpy(s->previous,v);
    if(!(v=field(&p,"highest")) || !number(v,&s->highest)) die("STATE_REFUSED");
    if(!(v=field(&p,"attempts")) || !number(v,&s->attempts) || s->attempts>2) die("STATE_REFUSED");
    if(!(v=field(&p,"healthy")) || !number(v,&s->healthy) || s->healthy>1 || *p) die("STATE_REFUSED");
    if(old_format && s->attempts==1) {
        s->healthy=1;s->attempts=0;log_event("LEGACY_CONFIRMED");
    }
    if(s->highest<base_epoch)s->highest=base_epoch;
    if(!state_format_ready && !publication_uncertain) {
        /* Normalize legacy confirmation BEFORE publishing the marker. A crash
         * leaves either a readable legacy record or the new semantics. Inline
         * format=2 records already identify their semantics across a crash. */
        char normalized[512];state_text(s,normalized,sizeof normalized);
        if((old_format && !try_atomic_text(STATE,normalized,DATA)) ||
           !try_atomic_text(STATE_FORMAT,"2\n",DATA)) {
            publication_uncertain=1;log_event("STATE_FORMAT_FAILED");
        } else state_format_ready=1;
    }
    if(inline_format && state_format_ready) {
        char normalized[512];state_text(s,normalized,sizeof normalized);
        if(!try_atomic_text(STATE,normalized,DATA)) {
            publication_uncertain=1;log_event("STATE_FORMAT_FAILED");
        }
    }
}
static int try_save_state(struct state *s) {
    if(!state_format_ready)return 0;
#ifdef DISC_TEST_TRIAL_IO
    if(!s->healthy && s->attempts){errno=ENOSPC;return 0;}
#endif
#ifdef DISC_TEST_STATE_RESTORE
    static unsigned writes;
    if(writes++)return 0;
#endif
#ifdef DISC_TEST_STATE_IO
    (void)s; return 0;
#endif
#ifdef DISC_TEST_STATE_SECOND
    static unsigned second;
    if(++second==2){errno=EIO;return 0;}
#endif
    char buf[512];state_text(s,buf,sizeof buf);
    return try_atomic_text(STATE,buf,DATA);
}
static void save_state(struct state *s) {
    if(!try_save_state(s))die("STATE_PUBLICATION_FAILED");
}
static void clean_dir(const char *dir) {
    /* Never recurse or follow a directory supplied by a bundle. */
    struct stat st;
    if(lstat(dir,&st)||!S_ISDIR(st.st_mode)||st.st_uid!=geteuid())return;
    char p[512];for(int i=0;i<6;i++){path(p,sizeof p,dir,i<4?names[i]:(i==4?"manifest":"signature"));unlink(p);} rmdir(dir);
}
static int copy_exact(int in, const char *out, unsigned n, mode_t mode) {
#ifdef DISC_TEST_STAGE_IO
    errno=ENOSPC; (void)in; (void)out; (void)n; (void)mode; return 0;
#endif
    int fd=open(out,O_WRONLY|O_CREAT|O_EXCL|O_NOFOLLOW,mode); if(fd<0) return 0;
    int ok=1;
    char buf[32768];
    while(n){
        size_t want=n<sizeof buf?n:sizeof buf;ssize_t got=read(in,buf,want);
        if(got<0 && errno==EINTR)continue;
        if(got<=0 || !write_all(fd,buf,(size_t)got)){ok=0;break;}
        n-=(unsigned)got;
    }
    if(fsync(fd))ok=0;
    if(close(fd))ok=0;
    return ok;
}
static unsigned be32(const unsigned char *p) {return (unsigned)p[0]<<24|(unsigned)p[1]<<16|(unsigned)p[2]<<8|p[3];}
static int same_bytes(int source, const char *file, unsigned n) {
    struct stat st;
    if(!regular(file,2047) || stat(file,&st) || st.st_size!=n)return 0;
    int fd=open(file,O_RDONLY|O_NOFOLLOW); if(fd<0)return 0;
    unsigned char a[2048],b[2048];
    ssize_t na=read(source,a,n),nb=read(fd,b,n);close(fd);
    return na==(ssize_t)n && nb==(ssize_t)n && !memcmp(a,b,n);
}
static int same_pending(const struct stat *a, const struct stat *b) {
    return S_ISREG(b->st_mode) && a->st_dev==b->st_dev && a->st_ino==b->st_ino &&
           a->st_size==b->st_size && a->st_mtim.tv_sec==b->st_mtim.tv_sec &&
           a->st_mtim.tv_nsec==b->st_mtim.tv_nsec && a->st_ctim.tv_sec==b->st_ctim.tv_sec &&
           a->st_ctim.tv_nsec==b->st_ctim.tv_nsec;
}
static void remove_pending(const struct stat *consumed) {
    /* A new download may have replaced the path during verification.
     * Writers must share update.lock to serialize the final check and unlink. */
    struct stat current;
    if(lstat(PENDING,&current)) {
        if(errno!=ENOENT)log_event("PENDING_CLEANUP_FAILED");
        return;
    }
    if(!same_pending(consumed,&current)){log_event("PENDING_CHANGED");return;}
    if(unlink(PENDING) || !sync_dir(DATA "/updates/pending"))log_event("PENDING_CLEANUP_FAILED");
}
static int pending_matches(const char *version, const struct stat *expected) {
    /* A metadata match only indicates possible interrupted cleanup. It
     * cannot authenticate either file or authorize deletion by itself. */
    const char *source=PENDING;
    if(!strcmp(version,"baseline") || !regular(source,MAX_PAYLOAD+4096))return 0;
    char dir[512],file[512];
    path(dir,sizeof dir,APP,version);
    if(bundle_directory(dir)!=RUN_OK)return 0;
    int fd=open(source,O_RDONLY|O_NOFOLLOW|O_NONBLOCK|O_CLOEXEC);if(fd<0)return 0;
    struct stat opened;
    if(fstat(fd,&opened) || !same_pending(expected,&opened)){close(fd);return 0;}
    unsigned char head[16];int consumed=0;
    if(read(fd,head,16)==16 && !memcmp(head,"DSPU0001",8)) {
        unsigned ml=be32(head+8),sl=be32(head+12);
        if(ml>0 && ml<=2047 && sl>0 && sl<=128) {
            path(file,sizeof file,dir,"manifest");
            if(same_bytes(fd,file,ml)) {
                path(file,sizeof file,dir,"signature");
                consumed=same_bytes(fd,file,sl);
            }
        }
    }
    close(fd);
    return consumed;
}
#ifdef DISC_TEST_SPACE
/* Host model: a fixed figure plus what this run released. The percentage
 * stands in for a filesystem that returns less than a file's length. */
#ifndef DISC_TEST_RECLAIM_PERCENT
#define DISC_TEST_RECLAIM_PERCENT 100
#endif
static uint64_t test_reclaimed;
#endif
static uint64_t space_available(void) {
#ifdef DISC_TEST_SPACE
    return (uint64_t)DISC_TEST_SPACE+test_reclaimed;
#else
    struct statvfs s;if(statvfs(DATA,&s))return 0;
    return (uint64_t)s.f_bavail*s.f_frsize;
#endif
}
static uint64_t space_required(uint64_t required) {
    uint64_t reserve=required/16;
    return required+(reserve<MIN_RESERVE ? MIN_RESERVE : reserve);
}
static int space_ok(uint64_t required) {
    return space_available()>=space_required(required);
}
/* Apparent bytes that unlinking one set's names would release. S97 can keep
 * the installed UI as a hard link to an unchanged older file: removing that
 * name frees nothing, so it is not counted. */
static uint64_t set_bytes(const char *dir) {
    char file[512];struct stat st;uint64_t total=0;
    for(int i=0;i<6;i++) {
        path(file,sizeof file,dir,i<4?names[i]:(i==4?"manifest":"signature"));
        if(!lstat(file,&st) && S_ISREG(st.st_mode) && st.st_nlink==1 && st.st_blocks>0)
            total+=(uint64_t)st.st_blocks*512;
    }
    return total;
}
/* UBIFS reports a file's length in st_blocks but stores it compressed, so a
 * deletion returns less than that. LZO seldom halves machine code, which
 * makes half a cautious figure. An unidentified filesystem gets the same. */
#define UBIFS_MAGIC 0x24051905UL
static uint64_t expected_credit(uint64_t apparent) {
    unsigned long type=0;int known=1;
#if defined(DISC_TEST_FS_TYPE)
    type=DISC_TEST_FS_TYPE;
#elif defined(__linux__) && !defined(DISC_TEST_SPACE)
    struct statfs fs;
    known=!statfs(DATA,&fs);
    if(known)type=(unsigned long)fs.f_type;
#endif
    return known && type!=UBIFS_MAGIC ? apparent : apparent/2;
}
static void released(uint64_t apparent) {
#ifdef DISC_TEST_SPACE
    test_reclaimed+=apparent*DISC_TEST_RECLAIM_PERCENT/100;
#else
    (void)apparent;
#ifdef __linux__
    /* UBIFS credits deleted files to statvfs only after a commit. */
    int data=open(DATA,O_RDONLY|O_DIRECTORY|O_NOFOLLOW|O_CLOEXEC);
    if(data>=0){(void)syncfs(data);close(data);}
#endif
#endif
}
static int save_attempt(const char *file, const char *identity, unsigned tries, unsigned final) {
    char record[4608];
    snprintf(record,sizeof record,"identity=%s\ntries=%u\nfinal=%u\n",identity,tries,final);
    return try_atomic_text(file,record,DATA);
}
static int attempt_budget(const char *file, const char *identity, unsigned *tries) {
    char prior[4608];unsigned final=0;*tries=0;
    struct stat st;
    if(lstat(file,&st)) {
        if(errno==ENOENT)return 1;
        log_event("ATTEMPT_RECORD_FAILED");return 0;
    }
    if(read_text_status(file,prior,sizeof prior)!=1){log_event("ATTEMPT_RECORD_FAILED");return 0;}
    {
        char *p=prior,*v=field(&p,"identity");
        if(v && !strcmp(v,identity)) {
            if(!(v=field(&p,"tries")) || !number(v,tries) || *tries>3 ||
               !(v=field(&p,"final")) || !number(v,&final) || final>1 || *p)*tries=final=0;
        }
    }
    if(final || *tries>=3){log_event("ALREADY_ATTEMPTED");return 0;}
    return 1;
}
/* Attempt identity is an operational retry key, not authentication. Sample at
 * most 128 KiB (including the entire bounded manifest/signature) using 4 KiB
 * of stack. FAT/exFAT inode/device/ctime values are not stable across mounts. */
static int card_identity(const char *source, const struct stat *st, char *out, size_t cap) {
    int fd=open(source,O_RDONLY|O_NOFOLLOW|O_NONBLOCK|O_CLOEXEC);if(fd<0)return 0;
    uint64_t hash=UINT64_C(14695981039346656037);unsigned char buf[4096];int ok=1;
    off_t starts[]={0,st->st_size>65536 ? st->st_size-65536 : st->st_size};
    for(unsigned i=0;i<2 && ok;i++) {
        off_t end=starts[i]+65536;if(end>st->st_size)end=st->st_size;
        for(off_t pos=starts[i];pos<end;) {
            size_t want=end-pos<(off_t)sizeof buf ? (size_t)(end-pos) : sizeof buf;
            ssize_t n=pread(fd,buf,want,pos);
            if(n<0 && errno==EINTR)continue;
            if(n<=0){ok=0;break;}
            for(ssize_t j=0;j<n;j++){hash^=buf[j];hash*=UINT64_C(1099511628211);}
            pos+=n;
        }
    }
    struct stat got;
    if(fstat(fd,&got) || got.st_dev!=st->st_dev || got.st_ino!=st->st_ino ||
       got.st_size!=st->st_size || got.st_mtim.tv_sec!=st->st_mtim.tv_sec ||
       got.st_mtim.tv_nsec!=st->st_mtim.tv_nsec)ok=0;
    if(close(fd))ok=0;
    if(ok)snprintf(out,cap,"card %lld %lld %ld %016llx %u",
                   (long long)st->st_size,(long long)st->st_mtim.tv_sec,st->st_mtim.tv_nsec,
                   (unsigned long long)hash,base_epoch);
    return ok;
}
static int final_source(const char *file, const char *source_id) {
    char prior[4608];if(read_text_status(file,prior,sizeof prior)!=1)return 0;
    char *p=prior,*v=field(&p,"identity");unsigned tries,final;size_t n=strlen(source_id);
    if(!v || strncmp(v,source_id,n) || v[n]!=' ')return 0;
    return (v=field(&p,"tries")) && number(v,&tries) && tries<=3 &&
           (v=field(&p,"final")) && number(v,&final) && final<=1 && !*p && (final || tries==3);
}
static void select_boot(struct state *s, int publish);
static uint64_t gc(struct state *s);
/* Two installed sets can leave no room for a third on the 69 MB volume. Give
 * up the OLDER rollback set, never the current one, and only when all of this
 * holds: the incoming manifest is authenticated and newer, the current set is
 * confirmed and was verified on this boot, and the space expected back would
 * admit the update. The current set then becomes the incoming trial's
 * rollback target, with the flashed baseline below it. */
static int retire_previous(struct state *s, uint64_t required) {
    if(!s->healthy || !strcmp(s->version,"baseline") || !strcmp(s->previous,"baseline") ||
       !strcmp(s->previous,s->version))return 0;
    char dir[512];struct stat st;
    path(dir,sizeof dir,APP,s->previous);
    if(bundle_directory(dir)!=RUN_OK)return 0;
    uint64_t apparent=set_bytes(dir),expected=expected_credit(apparent),available=space_available();
    /* Zero is also a failed statvfs, and no record fits on a full volume. */
    if(!available || available+expected<space_required(required))return 0;
    if(expected!=apparent)log_event("RETIREMENT_EXPECTS_HALF");
    /* Publish the shorter rollback chain BEFORE unlinking, so no durable
     * record ever names a set that is being removed. */
    struct state kept=*s;strcpy(kept.previous,"baseline");
    if(!try_save_state(&kept)) {
        log_event("STATE_PUBLICATION_FAILED");
        publication_uncertain=1;
        if(!try_save_state(s))log_event("STATE_RESTORE_FAILED");
        return 0;
    }
    *s=kept;clean_dir(dir);
    if(!sync_dir(APP))log_event("GC_SYNC_FAILED");
    released(apparent);
    log_event(lstat(dir,&st) && errno==ENOENT ? "PREVIOUS_RETIRED" : "PREVIOUS_RETIRE_INCOMPLETE");
    /* The expected figure was an estimate. Admission uses the measured one. */
    return space_ok(required);
}
/* Called only after the space check refused an authenticated newer update.
 * Leftovers of an interrupted publication or retirement go first, because
 * they would otherwise hold their blocks until the end of this boot. */
static int make_room(struct state *s, uint64_t required) {
    if(publication_uncertain || verification_rollback)return 0;
    uint64_t swept=gc(s);
    if(swept) {
        released(swept);
        if(space_ok(required))return 1;
    }
    return retire_previous(s,required);
}
static void install(const char *source, struct state *s, const char *slot) {
    /* All sources share one locked boot. Resolve trials before touching a
     * retry budget, and verify the selection before pending-file cleanup.
     * A confirmed app can defer its rollback check until a source is
     * eligible to stage. The final boot selection is always verified. */
    static int prepared;
    struct stat st;if(lstat(source,&st))return;
    int pending=!strcmp(source,PENDING);
    /* A damaged release could roll back to the pending download's version.
     * Check even an exhausted download for that case before skipping it. */
    if(!prepared && (!s->healthy || (pending &&
        (pending_matches(s->version,&st) || pending_matches(s->previous,&st))))) {
        select_boot(s,0);
        prepared=1;
    }
    /* select_boot verified the entire selected set and may have changed
     * it during rollback. Recheck both signed metadata files before unlink. */
    if(pending && prepared && !publication_uncertain && pending_matches(s->version,&st)) {
        remove_pending(&st);
        return;
    }
    if(publication_uncertain || (strcmp(s->version,"baseline") && !s->healthy)) return;
    /* Source is untrusted removable media. No symlinks/FIFOs/devices, bounded bytes. */
    if(!S_ISREG(st.st_mode)||st.st_size<16||st.st_size>MAX_PAYLOAD+4096){log_event("SOURCE_REFUSED");return;}
    /* Debit a bounded boot budget BEFORE staging, including interrupted boots.
     * Only deterministic rejections get a permanent verdict for this identity. */
    char attempted[512], trust_attempted[512], identity[4096], source_id[256], trust[3072], trust_slot[80];
    if(!strcmp(slot,"attempted-pending"))snprintf(source_id,sizeof source_id,"%llu %llu %llu %lld %ld %lld %ld %u",
             (unsigned long long)st.st_dev,(unsigned long long)st.st_ino,
             (unsigned long long)st.st_size,(long long)st.st_mtim.tv_sec,st.st_mtim.tv_nsec,
             (long long)st.st_ctim.tv_sec,st.st_ctim.tv_nsec,base_epoch);
    else if(!card_identity(source,&st,source_id,sizeof source_id)){log_event("SOURCE_IDENTITY_FAILED");return;}
    /* Hash execution/read failures also get only three boots. Cheap key
     * metadata permits retry after a changed trust root, even if hashing failed. */
    path(attempted,sizeof attempted,DATA,slot);
    int final=final_source(attempted,source_id);
    trust_digest(trust,sizeof trust,1);
    snprintf(identity,sizeof identity,"%s %s",source_id,trust);
    snprintf(trust_slot,sizeof trust_slot,"%s-trust",slot);
    path(trust_attempted,sizeof trust_attempted,DATA,trust_slot);
    unsigned tries=0;
    if(!attempt_budget(trust_attempted,identity,&tries))return;
    /* Final sources only recheck trust; they cannot stage on hash failure.
     * Keep this success path read-only. Failures still consume the bounded
     * trust budget; other sources debit BEFORE hashing (including interruption). */
    if(!final && !save_attempt(trust_attempted,identity,tries+1,0)){log_event("ATTEMPT_RECORD_FAILED");return;}
    if(!trust_digest(trust,sizeof trust,0)){
        if(final && !save_attempt(trust_attempted,identity,tries+1,0))log_event("ATTEMPT_RECORD_FAILED");
        log_event("TRUST_DIGEST_FAILED");return;
    }
    if(unlink(trust_attempted)) {
        if(errno!=ENOENT){log_event("ATTEMPT_RECORD_FAILED");return;}
    } else if(!sync_dir(DATA)){log_event("ATTEMPT_RECORD_FAILED");return;}
    snprintf(identity,sizeof identity,"%s %s",source_id,trust);
    if(!attempt_budget(attempted,identity,&tries))return;
    if(!prepared) {
        select_boot(s,0);
        prepared=1;
        if(publication_uncertain)return;
    }
    if(!save_attempt(attempted,identity,++tries,0)){log_event("ATTEMPT_RECORD_FAILED");return;}
    int fd=open(source,O_RDONLY|O_NOFOLLOW|O_NONBLOCK|O_CLOEXEC);if(fd<0){log_event("SOURCE_IO_FAILED");return;}
    struct stat opened;if(fstat(fd,&opened)||opened.st_dev!=st.st_dev||opened.st_ino!=st.st_ino||opened.st_size!=st.st_size){close(fd);return;}
    unsigned char head[16];if(read(fd,head,16)!=16)goto io_failed;
    if(memcmp(head,"DSPU0001",8)){log_event("FORMAT_REJECTED");goto rejected;}
    unsigned ml=be32(head+8),sl=be32(head+12);
    if(ml<1||ml>2047||sl<1||sl>128){log_event("FORMAT_REJECTED");goto rejected;}
    if((uint64_t)16+ml+sl>(uint64_t)st.st_size){log_event("LENGTH_REJECTED");goto rejected;}
    clean_dir(STAGE);
    if(mkdir(STAGE,0700)){log_event("STAGE_CREATE_FAILED");goto done;}
    if(!copy_exact(fd,STAGE "/manifest",ml,0600) || !copy_exact(fd,STAGE "/signature",sl,0600))goto io_failed;
    struct manifest m;
    int manifest_status=parse_manifest(STAGE,&m);
    if(manifest_status==-2)goto io_failed;
    if(!manifest_status){log_event("FORMAT_REJECTED");goto rejected;}
    enum result signature=signature_ok(STAGE);
    if(signature!=RUN_OK){log_event(signature==RUN_REJECT ? "AUTH_REJECTED" : "VERIFIER_FAILED");if(signature==RUN_REJECT)goto rejected;goto done;}
    if(manifest_status<0){log_event("COMPAT_REJECTED");goto rejected;}
    if(m.epoch<=s->highest){log_event("DOWNGRADE_REJECTED");goto rejected;}
    if(!strcmp(m.version,s->version)||!strcmp(m.version,s->previous)){log_event("VERSION_REUSED");goto rejected;}
    uint64_t size=16+ml+sl;for(int i=0;i<4;i++)size+=m.size[i];
    if(size!=(uint64_t)st.st_size){log_event("LENGTH_REJECTED");goto rejected;}
    if(!space_ok(m.space) && !make_room(s,m.space)){log_event("SPACE_REJECTED");goto done;}
    for(int i=0;i<4;i++){char p[512];path(p,sizeof p,STAGE,names[i]);if(!copy_exact(fd,p,m.size[i],0755))goto io_failed;}
    if(bundle_ok(STAGE,&m)!=RUN_OK){log_event("PAYLOAD_REJECTED");goto done;}
    char target[512];path(target,sizeof target,APP,m.version);
    /* A previous interrupted publication may have left an unselected directory. */
    if(!lstat(target,&st)) clean_dir(target);
    if(!sync_dir(STAGE) || rename(STAGE,target) || !sync_dir(APP))goto io_failed;
    struct state candidate=*s;
    strcpy(candidate.previous,s->version);strcpy(candidate.version,m.version);
    candidate.highest=m.epoch;candidate.attempts=0;candidate.healthy=0;
    if(!try_save_state(&candidate)) {
        log_event("STATE_PUBLICATION_FAILED");
        /* A rename may have happened before a failed directory fsync. Restore
         * the old state if possible; always retain its verified selection for
         * this boot. Preserve both complete sets, skip more installs/GC, and
         * let the next boot resolve the durable atomic record. */
        publication_uncertain=1;
        if(!try_save_state(s))log_event("STATE_RESTORE_FAILED");
        goto done;
    }
    *s=candidate;log_event("INSTALLED_TRIAL");
    /* State is durable before reclaiming the downloaded bundle. SD stays RO. */
    if(pending)remove_pending(&opened);
    goto done;
io_failed:
    log_event("STAGING_IO_FAILED");
    goto done;
rejected:
    if(!save_attempt(attempted,identity,tries,1))log_event("ATTEMPT_RECORD_FAILED");
done:
    close(fd);clean_dir(STAGE);
}
/* Verify the fallback once. Never recursively re-verify a boot-only fallback:
 * another transient failure must not turn an ENOSPC recovery into a fatal save. */
static enum result previous_boot(struct state *s, char *dir, size_t cap, struct manifest *m) {
    strcpy(s->version,s->previous);strcpy(s->previous,"baseline");s->attempts=0;s->healthy=1;
    path(dir,cap,APP,s->version);
    enum result result=!strcmp(s->version,"baseline") ? RUN_OK : bundle_ok(dir,m);
    if(result!=RUN_OK)strcpy(s->version,"baseline");
    return result;
}
static void select_boot(struct state *s, int publish) {
    char dir[512], record[256], linktemp[512];struct manifest m;
    path(dir,sizeof dir,APP,s->version);
    int exhausted=!s->healthy && s->attempts>=2;
    enum result valid=!strcmp(s->version,"baseline") ? RUN_OK : bundle_ok(dir,&m);
    if(valid!=RUN_OK)verification_rollback=1;
    if(strcmp(s->version,"baseline") && (exhausted || valid!=RUN_OK)) {
        enum result previous=previous_boot(s,dir,sizeof dir,&m);
        /* A transient error in EITHER set cannot durably discard that set. */
        if(valid==RUN_ERROR || previous==RUN_ERROR || publication_uncertain) {
            publication_uncertain=1;log_event("BOOT_ONLY_FALLBACK");
        } else if(!try_save_state(s)) {
            publication_uncertain=1;log_event("ROLLBACK_RECORD_FAILED");
        } else log_event("ROLLED_BACK");
    }
    if(!publish) return;
    if(strcmp(s->version,"baseline") && !s->healthy) {
        s->attempts++;
        if(publication_uncertain || !try_save_state(s)) {
            log_event("TRIAL_RECORD_FAILED");publication_uncertain=1;
            previous_boot(s,dir,sizeof dir,&m);
        }
    }
    if(strcmp(s->version,"baseline")) {
        snprintf(record,sizeof record,"%s\n",s->version);atomic_text(SELECTION,record,DISC_ROOT "/tmp");
    } else {unlink(SELECTION);strcpy(dir,DISC_ROOT "/opt/diskos/bin");}
    snprintf(linktemp,sizeof linktemp,"%s.new",LINK);unlink(linktemp);
    if(symlink(dir,linktemp)||rename(linktemp,LINK))die("SELECTION_FAILED");
    flush_dir(DISC_ROOT "/tmp");
    if(strcmp(s->version,"baseline")) printf("%s %s %u\n",dir,m.hash[0],m.size[0]);
}
static int process_exists(const char *file) {
    struct stat want,got;if(stat(file,&want))return 0;
    DIR *d=opendir(DISC_ROOT "/proc");if(!d)return 0;
    struct dirent *e;int ok=0;
    while((e=readdir(d))){if(!*e->d_name||strspn(e->d_name,"0123456789")!=strlen(e->d_name))continue;
        char p[512];snprintf(p,sizeof p,DISC_ROOT "/proc/%s/exe",e->d_name);
        if(!stat(p,&got)&&got.st_dev==want.st_dev&&got.st_ino==want.st_ino){ok=1;break;}}
    closedir(d);return ok;
}
/* Hashing can outlast a supervisor restart. Match the original S99 snapshot
 * (PID, start time, inode) and that PID's executable after all slow checks.
 * During backoff the old record can still exist without its process. */
static int trial_owner_alive(const char *expected, const char *dir) {
    char record[96], file[512], proc[512], line[1024];
    struct stat want, got;
    if(!read_text(DISC_ROOT "/run/disc-spotify/native.owner",record,sizeof record))return 0;
    record[strlen(record)-1]=0;
    if(strcmp(record,expected))return 0;
    char *start=strchr(record,' ');
    if(!start)return 0;
    *start++=0;
    char *inode=strchr(start,' ');
    if(!inode)return 0;
    *inode++=0;
    unsigned pid;
    if(!number(record,&pid) || pid<=1)return 0;
    path(file,sizeof file,dir,names[1]);
    if(stat(file,&want))return 0;
    char id[32];
    snprintf(id,sizeof id,"%llu",(unsigned long long)want.st_ino);
    if(strcmp(inode,id))return 0;

    /* Pin the proc directory across both lookups. The kernel can recycle
     * a PID while the supervisor still holds the preceding owner's record. */
    path(proc,sizeof proc,DISC_ROOT "/proc",record);
    int task=open(proc,O_RDONLY|O_DIRECTORY|O_NOFOLLOW|O_CLOEXEC);
    if(task<0)return 0;
    int fd=openat(task,"stat",O_RDONLY|O_NOFOLLOW|O_CLOEXEC);
    if(fd<0){close(task);return 0;}
    ssize_t n;
    do {n=read(fd,line,sizeof line-1);}while(n<0 && errno==EINTR);
    close(fd);
    int live=!fstatat(task,"exe",&got,0) && want.st_dev==got.st_dev && want.st_ino==got.st_ino;
    close(task);
    if(!live || n<=0)return 0;
    line[n]=0;
    /* Field 22 is the start tick. comm may itself contain spaces and ')'. */
    char *field=strrchr(line,')');
    if(!field)return 0;
    for(int i=3;i<=22;i++){
        field=strchr(field,' ');
        if(!field)return 0;
        field++;
    }
    char *end=strchr(field,' ');
    if(!end || end==field)return 0;
    *end=0;
    if(strcmp(field,start))return 0;
    return lstat(DISC_ROOT "/run/disc-spotify/native.stop",&got)<0 && errno==ENOENT;
}
static void healthy(struct state *s, const char *trial_owner) {
    char selected[64], dir[512], file[512];struct manifest m;
    if(!read_text(SELECTION,selected,sizeof selected))die("NO_SELECTION");
    selected[strlen(selected)-1]=0;
    if(strcmp(selected,s->version))die("SELECTION_CHANGED");
    /* S99 only needs to confirm a trial. An explicit health check must
     * still verify the running set even after permanent confirmation. */
    if(trial_owner && s->healthy)return;
    path(dir,sizeof dir,APP,s->version);if(bundle_ok(dir,&m)!=RUN_OK)die("HEALTH_VERIFY_FAILED");
    /* Startup liveness only: exact inodes, independent of comm/argv0 (often 'exe'). */
    for(int i=0;i<3;i++){
        if(i==0) {
            /* S97's fast path may retain a different inode with identical UI
             * bytes (e.g. native-only release). Bind health to its verified
             * installed UI, not necessarily the bundle's hardlink. */
            snprintf(file,sizeof file,DISC_ROOT "/usr/data/mq_ui");
            if(hash_ok(file,m.size[0],m.hash[0])!=RUN_OK)die("UI_HEALTH_VERIFY_FAILED");
        } else path(file,sizeof file,dir,names[i]);
        if(i==1 && trial_owner)continue; /* Check the specific native PID last. */
        if(!process_exists(file))die("STARTUP_NOT_HEALTHY");
    }
    if(trial_owner && !trial_owner_alive(trial_owner,dir))die("TRIAL_OWNER_CHANGED");
    if(!s->healthy) {
        s->healthy=1;s->attempts=0;save_state(s);log_event("STARTUP_HEALTHY");
    }
}
static uint64_t gc(struct state *s) {
    DIR *d=opendir(APP);if(!d)return 0;struct dirent *e;uint64_t apparent=0;
    while((e=readdir(d))){if(!version_ok(e->d_name)||!strcmp(e->d_name,s->version)||!strcmp(e->d_name,s->previous))continue;
        char dir[512];struct stat st;path(dir,sizeof dir,APP,e->d_name);
        if(!lstat(dir,&st)&&S_ISDIR(st.st_mode)&&st.st_uid==geteuid()){apparent+=set_bytes(dir);clean_dir(dir);}}
    closedir(d);if(!sync_dir(APP))log_event("GC_SYNC_FAILED");
    return apparent;
}
/* The stock player/UI mounts music at /tmp/sdcard AFTER S97. At boot only,
 * borrow a READ-ONLY SD view in a private mount namespace. Namespace teardown
 * cleans it even on SIGKILL; never mount USB, write media or change host mounts.
 * If the kernel lacks mount namespaces the Wi-Fi/pending path still works.
 */
static void card_update(struct state *s) {
    install(DISC_ROOT "/tmp/sdcard/disc-spotify-update.dspu",s,"attempted-sdcard");
    install(DISC_ROOT "/mnt/external_sd/disc-spotify-update.dspu",s,"attempted-external");
    if (publication_uncertain) return;
    if (DISC_ROOT[0]) return; /* host test root: never probe host block devices */
    #ifdef __linux__
    struct stat st;
    if(lstat("/dev/mmcblk0p1",&st)||!S_ISBLK(st.st_mode)) return;
    if(unshare(CLONE_NEWNS)||mount(NULL,"/",NULL,MS_REC|MS_PRIVATE,NULL)) {
        log_event("SD_PRIVATE_VIEW_UNAVAILABLE");return;
    }
    directory("/tmp/disc-update-media");
    unsigned long flags=MS_RDONLY|MS_NOSUID|MS_NODEV|MS_NOEXEC;
    if(mount("/dev/mmcblk0p1","/tmp/disc-update-media","exfat",flags,NULL) &&
       mount("/dev/mmcblk0p1","/tmp/disc-update-media","vfat",flags,NULL)) {
        log_event("SD_READONLY_MOUNT_UNAVAILABLE");return;
    }
    install("/tmp/disc-update-media/disc-spotify-update.dspu",s,"attempted-private-sd");
    if(umount("/tmp/disc-update-media"))log_event("SD_VIEW_RETIRES_ON_EXIT");
    #endif
}
int main(int argc,char **argv) {
    umask(077);alarm(140);
    if(argc<2)return 2;
    int trial_only=!strcmp(argv[1],"confirm-trial");
    if(argc!=(trial_only ? 3 : 2))return 2;
    if(!trial_only && strcmp(argv[1],"boot") && strcmp(argv[1],"healthy"))return 2;
    /* Refuse symlinked userdata and private state ancestors. */
    struct stat st;if(lstat(DISC_ROOT "/usr/data",&st)||!S_ISDIR(st.st_mode))die("USERDATA_REFUSED");
    directory(DATA);directory(APP);directory(DATA "/updates");directory(DATA "/updates/pending");
    int lock=open(DATA "/update.lock",O_WRONLY|O_CREAT|O_NOFOLLOW|O_NONBLOCK|O_CLOEXEC,0600);
    if(lock<0||fstat(lock,&st)||!S_ISREG(st.st_mode)||st.st_uid!=geteuid()||st.st_nlink!=1||(st.st_mode&0077)||flock(lock,LOCK_EX|LOCK_NB))die("BUSY_OR_LOCK_REFUSED");
    logfd=open(DATA "/update.log",O_WRONLY|O_CREAT|O_APPEND|O_NOFOLLOW|O_NONBLOCK|O_CLOEXEC,0600);
    if(logfd<0||fstat(logfd,&st)||!S_ISREG(st.st_mode)||st.st_nlink!=1||st.st_uid!=geteuid()||(st.st_mode&0077)) {logfd=-1;die("LOG_REFUSED");}
    char floor[32];
    if(!read_text(TRUST "/base-epoch",floor,sizeof floor))die("BASE_EPOCH_REFUSED");
    floor[strlen(floor)-1]=0;
    if(!number(floor,&base_epoch))die("BASE_EPOCH_REFUSED");
    struct state s;load_state(&s);
    if(trial_only || !strcmp(argv[1],"healthy")){healthy(&s,trial_only ? argv[2] : NULL);return 0;}
    unlink(SELECTION);unlink(LINK);clean_dir(STAGE);
    install(PENDING,&s,"attempted-pending");
    if(!publication_uncertain)card_update(&s);
    select_boot(&s,1);if(!publication_uncertain && !verification_rollback)gc(&s);return 0;
}
