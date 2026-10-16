/* SPDX-License-Identifier: GPL-3.0-or-later */
#include "spotify_ipc.h"
#include "spotify_json.h"
#include <errno.h>
#include <fcntl.h>
#include <limits.h>
#include <poll.h>
#include <stdio.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/un.h>
#include <time.h>
#include <unistd.h>

uint64_t sp_now_ms(void) {
    struct timespec ts;
    if(clock_gettime(CLOCK_MONOTONIC, &ts)) return UINT64_MAX;
    return (uint64_t)ts.tv_sec * 1000 + (unsigned long)ts.tv_nsec / 1000000;
}
void sp_init(sp_client *c) { memset(c, 0, sizeof *c); c->fd = -1; }
void sp_cancel(sp_client *c) { if(c->fd >= 0) close(c->fd); c->fd = -1; c->stage = 0; }
bool sp_busy(const sp_client *c) { return c->fd >= 0; }
static int fail(sp_client *c, const char *error) {
    snprintf(c->error, sizeof c->error, "%s", error);
    c->ok = c->accepted = false;
    sp_cancel(c);
    return -1;
}


int sp_parse(sp_client *c,const char *json,size_t length) {
    static const char *const root_names[]={"v","ok","accepted","error","status"};
    static const char *const status_names[]={"phase","connected","active","playback","uri","title","artist","album","duration_ms","position_ms","position_estimated","volume_percent"};
    jsmn_parser parser; jsmntok_t tokens[64]; int root[5],v[12];
    if(length==0||length>=sizeof c->response) return -1;
    jsmn_init(&parser); int nt=jsmn_parse(&parser,json,length,tokens,64);
    if(nt<1||tokens[0].type!=JSMN_OBJECT||!gap(json,0,tokens[0].start,0)||!gap(json,tokens[0].end,(int)length,0)) return -1;
    if(fields(json,tokens,nt,0,root_names,5,root)||fields(json,tokens,nt,root[4],status_names,12,v)) return -1;
    uint32_t version,volume; bool ok,accepted; char error[48]; sp_status status={0};
    if(number(json,&tokens[root[0]],&version)||version!=1||boolean(json,&tokens[root[1]],&ok)||boolean(json,&tokens[root[2]],&accepted)) return -1;
    if(tokens[root[3]].type==JSMN_PRIMITIVE && equal(json,&tokens[root[3]],"null")) error[0]=0;
    else if(text(json,&tokens[root[3]],error,sizeof error)||!error[0]) return -1;
    if(ok!=(error[0]==0)||(accepted&&!ok)||(c->command==SP_STATUS&&accepted)) return -1;
    if(text(json,&tokens[v[0]],status.phase,sizeof status.phase)||boolean(json,&tokens[v[1]],&status.connected)||boolean(json,&tokens[v[2]],&status.active)
       ||text(json,&tokens[v[3]],status.playback,sizeof status.playback)||text(json,&tokens[v[4]],status.uri,sizeof status.uri)
       ||text(json,&tokens[v[5]],status.title,sizeof status.title)||text(json,&tokens[v[6]],status.artist,sizeof status.artist)
       ||text(json,&tokens[v[7]],status.album,sizeof status.album)||number(json,&tokens[v[8]],&status.duration_ms)
       ||number(json,&tokens[v[9]],&status.position_ms)||boolean(json,&tokens[v[10]],&status.estimated)
       ||number(json,&tokens[v[11]],&volume)||volume>100) return -1;
    if(status.active&&!status.connected) return -1;
    if(strcmp(status.playback,"idle")&&strcmp(status.playback,"loading")&&strcmp(status.playback,"playing")&&strcmp(status.playback,"paused")&&strcmp(status.playback,"stopped")&&strcmp(status.playback,"unavailable")) return -1;
    if(status.estimated&&(!status.active||strcmp(status.playback,"playing"))) return -1;
    if(status.duration_ms&&status.position_ms>status.duration_ms) return -1;
    status.volume=volume; c->status=status; c->ok=ok; c->accepted=accepted;
    snprintf(c->error,sizeof c->error,"%s",error);
    return 0;
}

static int peer(int fd) {
#ifdef __linux__
    struct ucred cred; socklen_t length=sizeof cred;
    return getsockopt(fd,SOL_SOCKET,SO_PEERCRED,&cred,&length)||length!=sizeof cred||cred.uid!=geteuid() ? -1 : 0;
#else
    uid_t uid; gid_t gid;
    return getpeereid(fd,&uid,&gid)||uid!=geteuid() ? -1 : 0;
#endif
}
static int begin(sp_client *c,const char *path,sp_command command,uint32_t value,const char *uri,uint64_t now) {
    static const char *const names[]={"status","play","pause","toggle","next","previous","seek","volume","load"};
    if(sp_busy(c)) return -1;
    if(now>UINT64_MAX-1500) return fail(c,"clock_unavailable");
    if((unsigned)command>=sizeof names/sizeof names[0]||(command==SP_VOLUME&&value>100)) return fail(c,"invalid_command");
    if((command==SP_LOAD)!=!!uri||(uri&&!track_uri(uri))) return fail(c,"invalid_track_uri");
    struct sockaddr_un address={0}; char parent[sizeof address.sun_path]; struct stat info;
    if(!path||path[0]!='/'||strlen(path)>=sizeof address.sun_path) return fail(c,"invalid_socket_path");
    snprintf(parent,sizeof parent,"%s",path); char *slash=strrchr(parent,'/'); *slash=0;
    if(lstat(parent,&info)||!S_ISDIR(info.st_mode)||info.st_uid!=geteuid()||(info.st_mode&077)) return fail(c,"private_socket_required");
    if(lstat(path,&info)||!S_ISSOCK(info.st_mode)||info.st_uid!=geteuid()||(info.st_mode&077)) return fail(c,"receiver_unavailable");
    int fd=socket(AF_UNIX,SOCK_STREAM,0);
    if(fd<0) return fail(c,"socket_failed");
    c->fd=fd;
    if(fcntl(fd,F_SETFD,FD_CLOEXEC)||fcntl(fd,F_SETFL,O_NONBLOCK)) return fail(c,"socket_failed");
#ifdef SO_NOSIGPIPE
    int one=1; if(setsockopt(fd,SOL_SOCKET,SO_NOSIGPIPE,&one,sizeof one)) return fail(c,"socket_failed");
#endif
    address.sun_family=AF_UNIX; snprintf(address.sun_path,sizeof address.sun_path,"%s",path);
    int result=connect(fd,(struct sockaddr*)&address,sizeof address);
    if(result<0&&errno!=EINPROGRESS) return fail(c,"receiver_unavailable");
    c->command=command; c->stage=result==0?2:1; c->sent=c->received=0;
    c->ok=c->accepted=false; c->error[0]=0; c->deadline=now+1500;
    int n;
    if(command==SP_LOAD)
        n=snprintf(c->request,sizeof c->request,"{\"v\":1,\"command\":\"load\",\"uri\":\"%s\"}\n",uri);
    else if(command==SP_SEEK||command==SP_VOLUME)
        n=snprintf(c->request,sizeof c->request,"{\"v\":1,\"command\":\"%s\",\"%s\":%u}\n",names[command],command==SP_SEEK?"position_ms":"volume_percent",value);
    else n=snprintf(c->request,sizeof c->request,"{\"v\":1,\"command\":\"%s\"}\n",names[command]);
    if(n<0||(size_t)n>=sizeof c->request) return fail(c,"invalid_command");
    c->request_len=(size_t)n;
    return 0;
}
int sp_begin(sp_client *c,const char *path,sp_command command,uint32_t value,uint64_t now) {
    return begin(c,path,command,value,NULL,now);
}
int sp_begin_load(sp_client *c,const char *path,const char *uri,uint64_t now) {
    return begin(c,path,SP_LOAD,0,uri,now);
}
int sp_step(sp_client *c,uint64_t now) {
    if(!sp_busy(c)) return -1;
    if(now>=c->deadline) return fail(c,"request_timeout");
    struct pollfd p={c->fd,c->stage<3?POLLOUT:POLLIN,0};
    int ready=poll(&p,1,0);
    if(ready<0) return errno==EINTR?0:fail(c,"socket_failed");
    if(!ready) return 0;
    if(c->stage==1) {
        int error=0; socklen_t size=sizeof error;
        if(getsockopt(c->fd,SOL_SOCKET,SO_ERROR,&error,&size)||error||peer(c->fd)) return fail(c,"wrong_or_unavailable_peer");
        c->stage=2;
    } else if(c->stage==2&&peer(c->fd)) return fail(c,"wrong_or_unavailable_peer");
    if(c->stage==2) {
#ifdef MSG_NOSIGNAL
        ssize_t n=send(c->fd,c->request+c->sent,c->request_len-c->sent,MSG_NOSIGNAL);
#else
        ssize_t n=send(c->fd,c->request+c->sent,c->request_len-c->sent,0);
#endif
        if(n<0) return errno==EAGAIN||errno==EWOULDBLOCK||errno==EINTR?0:fail(c,"request_failed");
        c->sent+=(size_t)n; if(c->sent==c->request_len) c->stage=3;
        return 0;
    }
    if(c->received==sizeof c->response) return fail(c,"response_too_large");
    ssize_t n=recv(c->fd,c->response+c->received,sizeof c->response-c->received,0);
    if(n<=0) {
        if(n<0&&(errno==EAGAIN||errno==EWOULDBLOCK||errno==EINTR)) return 0;
        return fail(c,"response_incomplete");
    }
    char *newline=memchr(c->response+c->received,'\n',(size_t)n);
    c->received+=(size_t)n;
    if(!newline) return 0;
    size_t length=(size_t)(newline-c->response);
    if(length+1!=c->received||sp_parse(c,c->response,length)) return fail(c,"invalid_response");
    sp_cancel(c);
    return 1;
}
