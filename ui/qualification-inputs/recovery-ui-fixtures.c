/* SPDX-License-Identifier: GPL-3.0-or-later */
/* Generated states only. Compile the actual widget in this translation unit so
 * tests inspect its private state without adding a production mutation API. */
#define main inherited_playback_fixture_main
#include "qualification-inputs/parent-playback-headless.c"
#undef main
#include "spotify_catalog.c"
#include <errno.h>
#include <fcntl.h>
#include <poll.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/un.h>

static unsigned recovery_checks;
#define REQUIRE(value) do { assert(value);recovery_checks++; } while(0)
static const char *fixture_instance="aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
static int listener=-1;
static struct stat owned_socket;

static void state_json(char *out,size_t capacity,const char *phase,bool busy,bool grant,
                       const char *play_phase,uint64_t generation,bool pending,bool joined,
                       bool accepted,const char *error) {
    const char *auth=grant?"complete":!strcmp(phase,"saving")?"saving":"idle";
    int n=snprintf(out,capacity,
        "{\"v\":7,\"ok\":%s,\"accepted\":%s,\"error\":%s,\"state\":{"
        "\"phase\":\"%s\",\"busy\":%s,\"generation\":100,\"query\":\"\",\"offset\":0,"
        "\"tracks\":[],\"has_more\":false,\"error\":null,\"load_queued\":false,"
        "\"grant_present\":%s,\"authorization\":{\"id\":%u,\"phase\":\"%s\",\"phone_url\":\"\","
        "\"remaining_ms\":0,\"cancelable\":false,\"step\":\"playback\"},\"paging_qualified\":false,"
        "\"playback\":{\"phase\":\"%s\",\"generation\":%" PRIu64 ",\"pcm_samples\":0,\"pcm_nonzero\":0,"
        "\"sink_running\":false,\"failed\":false,\"control_pending\":%s,\"join_complete\":%s,\"load_pending\":false}}}",
        error?"false":"true",accepted?"true":"false",error?error:"null",phase,busy?"true":"false",
        grant?"true":"false",!strcmp(auth,"saving")?1u:0u,auth,play_phase,generation,
        pending?"true":"false",joined?"true":"false");
    REQUIRE(n>0&&(size_t)n<capacity);
}
static void initial_pin(void) {
    cat_init(&client);client.native_pinned=true;
    snprintf(client.native_instance,sizeof client.native_instance,"%s",fixture_instance);
    client.native_inode=(uint64_t)owned_socket.st_ino;
    client.native_device=(uint64_t)owned_socket.st_dev;
}
static void inject(const char *phase,bool busy,bool grant,const char *play_phase,
                   uint64_t generation,bool pending,bool joined) {
    char json[2048];state_json(json,sizeof json,phase,busy,grant,play_phase,generation,pending,joined,false,NULL);
    client.command=CAT_STATUS;REQUIRE(cat_parse(&client,json,strlen(json))==0);
    valid=true;render();
}
static int receive_request(const char *expected) {
    struct pollfd ready={listener,POLLIN,0};REQUIRE(poll(&ready,1,500)==1);
    int fd=accept(listener,NULL,NULL);REQUIRE(fd>=0);
    char request[512]={0};size_t used=0;uint64_t deadline=sp_now_ms()+1000;
    while(!memchr(request,'\n',used)) {
        assert(sp_now_ms()<deadline);tick(NULL);
        struct pollfd data={fd,POLLIN,0};if(poll(&data,1,10)<=0) continue;
        ssize_t count=read(fd,request+used,sizeof request-1-used);REQUIRE(count>0);
        used+=(size_t)count;REQUIRE(used<sizeof request-1);
    }
    REQUIRE(!strcmp(request,expected));return fd;
}
static void answer(int fd,const char *json) {
    size_t length=strlen(json);REQUIRE(write(fd,json,length)==(ssize_t)length);
    REQUIRE(write(fd,"\n",1)==1);REQUIRE(close(fd)==0);
    uint64_t deadline=sp_now_ms()+1000;
    while(cat_busy(&client)) { assert(sp_now_ms()<deadline);tick(NULL);usleep(1000); }
    REQUIRE(valid);
}
static void status_answer(const char *phase,bool busy,bool grant,const char *play_phase,
                          uint64_t generation,bool pending,bool joined) {
    begin(CAT_STATUS,NULL,0,0,0);
    int fd=receive_request("{\"v\":7,\"command\":\"status\"}\n");
    char json[2048];state_json(json,sizeof json,phase,busy,grant,play_phase,generation,pending,joined,false,NULL);
    answer(fd,json);
}
static void no_control(const char *phase) {
    control_wait=CAT_STATUS;logout_pending=false;
    inject(phase,true,false,"idle",0,false,false);
    REQUIRE(lv_obj_has_flag(sign_out,LV_OBJ_FLAG_HIDDEN));
    REQUIRE(lv_obj_has_flag(stop_button,LV_OBJ_FLAG_HIDDEN));
    REQUIRE(!can_control(CAT_STOP)&&!can_logout());
    lv_obj_send_event(stop_button,LV_EVENT_CLICKED,NULL);
    lv_obj_send_event(sign_out,LV_EVENT_CLICKED,NULL);
    REQUIRE(!cat_busy(&client));
}
static void recovery_parser(void) {
    char json[2048];cat_client parsed;cat_init(&parsed);parsed.command=CAT_STATUS;
    const char *play_phases[]={"idle","loading","playing","paused","stopped","ended","failed","closed"};
    for(unsigned i=0;i<sizeof play_phases/sizeof play_phases[0];i++) {
        state_json(json,sizeof json,"recovering",true,false,play_phases[i],7,false,i==7,false,NULL);
        REQUIRE(cat_parse(&parsed,json,strlen(json))==0);
    }
    state_json(json,sizeof json,"recovering",false,false,"closed",7,false,true,false,NULL);
    REQUIRE(cat_parse(&parsed,json,strlen(json))==0);
    state_json(json,sizeof json,"recovering",true,true,"idle",7,false,false,false,NULL);
    REQUIRE(cat_parse(&parsed,json,strlen(json))<0);
    state_json(json,sizeof json,"invented_recovery",true,false,"idle",7,false,false,false,NULL);
    REQUIRE(cat_parse(&parsed,json,strlen(json))<0);
    state_json(json,sizeof json,"restoring",true,false,"idle",0,false,false,false,NULL);
    REQUIRE(cat_parse(&parsed,json,strlen(json))==0);
    state_json(json,sizeof json,"saving",true,false,"idle",0,false,false,false,NULL);
    REQUIRE(cat_parse(&parsed,json,strlen(json))==0);
    cat_cancel(&parsed);
}
int main(int argc,char **argv) {
    REQUIRE(argc==1||(argc==2&&!strcmp(argv[1],"/out")));
    recovery_parser();
    struct stat directory;REQUIRE(lstat("/usr/data/disc-spotify",&directory)==0);
    REQUIRE(S_ISDIR(directory.st_mode)&&directory.st_uid==geteuid()&&(directory.st_mode&0777)==0700);
    REQUIRE(lstat(DISC_SPOTIFY_CATALOG_SOCKET,&owned_socket)<0&&errno==ENOENT);
    listener=socket(AF_UNIX,SOCK_STREAM,0);REQUIRE(listener>=0);
    struct sockaddr_un address={0};address.sun_family=AF_UNIX;
    snprintf(address.sun_path,sizeof address.sun_path,"%s",DISC_SPOTIFY_CATALOG_SOCKET);
    REQUIRE(bind(listener,(struct sockaddr*)&address,sizeof address)==0);
    REQUIRE(chmod(DISC_SPOTIFY_CATALOG_SOCKET,0600)==0&&listen(listener,8)==0);
    REQUIRE(lstat(DISC_SPOTIFY_CATALOG_SOCKET,&owned_socket)==0);
    lv_init();lv_display_t *display=lv_display_create(360,360);REQUIRE(display!=NULL);
    lv_display_set_color_format(display,LV_COLOR_FORMAT_XRGB8888);
    lv_display_set_buffers(display,pixels,NULL,sizeof pixels,LV_DISPLAY_RENDER_MODE_FULL);
    lv_display_set_flush_cb(display,flush);spotify_create(lv_screen_active());
    initial_pin();visible=true;lv_obj_remove_flag(panel,LV_OBJ_FLAG_HIDDEN);
    lv_timer_pause(timer);
    inject("ready",false,true,"paused",7,true,false);
    control_wait=CAT_PAUSE;control_generation=7;control_deadline=sp_now_ms()+15000;
    status_answer("recovering",true,false,"closed",7,true,true);
    REQUIRE(control_wait==CAT_STATUS);
    REQUIRE(!strcmp(lv_label_get_text(auth_title),"Reconnecting Spotify..."));
    REQUIRE(!lv_obj_has_flag(sign_out,LV_OBJ_FLAG_HIDDEN)&&!lv_obj_has_state(sign_out,LV_STATE_DISABLED));
    REQUIRE(!lv_obj_has_flag(stop_button,LV_OBJ_FLAG_HIDDEN)&&!lv_obj_has_state(stop_button,LV_STATE_DISABLED));
    REQUIRE(lv_obj_has_flag(pause_button,LV_OBJ_FLAG_HIDDEN)&&lv_obj_has_flag(resume_button,LV_OBJ_FLAG_HIDDEN));
    REQUIRE(lv_obj_has_state(bar,LV_STATE_DISABLED)&&lv_obj_has_state(liked_songs,LV_STATE_DISABLED));
    REQUIRE(!can_enroll()&&!can_select()&&!shown_code[0]);
    if(argc==2) capture(display,lv_screen_active(),argv[1],"recovering-synthetic");
    lv_obj_send_event(pause_button,LV_EVENT_CLICKED,NULL);
    lv_obj_send_event(resume_button,LV_EVENT_CLICKED,NULL);
    lv_obj_send_event(sign_in,LV_EVENT_CLICKED,NULL);REQUIRE(!cat_busy(&client));
    lv_obj_send_event(stop_button,LV_EVENT_CLICKED,NULL);
    int fd=receive_request("{\"v\":7,\"command\":\"stop\",\"instance_id\":\"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\",\"generation\":7}\n");
    REQUIRE(control_wait==CAT_STOP);
    char json[2048];state_json(json,sizeof json,"recovering",true,false,"closed",7,false,true,false,NULL);
    answer(fd,json);REQUIRE(control_wait==CAT_STATUS&&!strcmp(client.state.playback.phase,"closed"));
    lv_obj_send_event(stop_button,LV_EVENT_CLICKED,NULL);
    fd=receive_request("{\"v\":7,\"command\":\"stop\",\"instance_id\":\"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\",\"generation\":7}\n");
    state_json(json,sizeof json,"recovering",true,false,"idle",8,false,false,false,"\"stale_playback\"");
    answer(fd,json);REQUIRE(control_wait==CAT_STATUS&&client.state.playback.generation==8);
    REQUIRE(!lv_obj_has_state(stop_button,LV_STATE_DISABLED));
    lv_obj_send_event(sign_out,LV_EVENT_CLICKED,NULL);
    fd=receive_request("{\"v\":7,\"command\":\"logout\",\"instance_id\":\"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\",\"generation\":8}\n");
    state_json(json,sizeof json,"signing_out",true,false,"closed",8,false,true,true,NULL);
    answer(fd,json);REQUIRE(logout_pending);
    status_answer("signed_out",false,false,"closed",8,false,true);
    REQUIRE(!logout_pending&&client.state.playback.join_complete&&!client.state.grant_present);
    no_control("restoring");no_control("saving");
    /* A newly pinned INFO epoch clears old gesture ownership, without replaying
     * it. The automatic follow-up STATUS is separately answered below. */
    control_wait=CAT_RESUME;control_generation=8;control_deadline=sp_now_ms()+15000;
    logout_pending=true;begin(CAT_INFO,NULL,0,0,0);
    fd=receive_request("{\"v\":7,\"command\":\"info\"}\n");
    const char *info="{\"v\":7,\"ok\":true,\"accepted\":false,\"error\":null,\"info\":{\"client_id\":\"65b708073fc0480ea92a077233ca87bd\",\"pairing_url\":\"https://accounts.spotify.com/pair\",\"backend\":\"native\",\"instance_id\":\"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb\"}}";
    REQUIRE(write(fd,info,strlen(info))==(ssize_t)strlen(info)&&write(fd,"\n",1)==1&&close(fd)==0);
    uint64_t info_deadline=sp_now_ms()+1000;
    while(client.command==CAT_INFO&&cat_busy(&client)) { assert(sp_now_ms()<info_deadline);tick(NULL);usleep(1000); }
    REQUIRE(control_wait==CAT_STATUS&&!logout_pending&&!strcmp(client.native_instance,"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"));
    fd=receive_request("{\"v\":7,\"command\":\"status\"}\n");
    state_json(json,sizeof json,"recovering",true,false,"idle",0,false,false,false,NULL);answer(fd,json);
    REQUIRE(!shown_code[0]&&can_logout()&&can_control(CAT_STOP));
    initial_pin();inject("recovering",true,false,"idle",0,false,false);
    cat_client stale=client;
    REQUIRE(cat_begin_playback(&stale,DISC_SPOTIFY_CATALOG_SOCKET,CAT_STOP,"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",0,sp_now_ms())<0);
    REQUIRE(!cat_busy(&stale));
    spotify_catalog_visibility(false);REQUIRE(!cat_busy(&client)&&!shown_code[0]);
    REQUIRE(close(listener)==0);struct stat final;
    REQUIRE(lstat(DISC_SPOTIFY_CATALOG_SOCKET,&final)==0&&final.st_dev==owned_socket.st_dev&&final.st_ino==owned_socket.st_ino);
    REQUIRE(unlink(DISC_SPOTIFY_CATALOG_SOCKET)==0);
    printf("{\"event\":\"resident_recovery_ui_fixture_summary\",\"success\":true,\"fixture_only\":true,\"checks\":%u,\"recovery_stop\":true,\"recovery_logout\":true,\"stale_control_rejected\":true,\"old_wait_cleared\":true,\"normal_auth_gates_preserved\":true,\"socket_removed\":true,\"synthetic_service_only\":true,\"real_authentication_qualified\":false,\"real_pcm_qualified\":false,\"hardware_actions\":0}\n",recovery_checks);
    return 0;
}
