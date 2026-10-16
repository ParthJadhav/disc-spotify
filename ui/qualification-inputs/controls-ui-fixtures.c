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
    valid=true;page_visible=grant&&!busy;render();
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
static void page_json(char *out,size_t capacity,uint64_t generation,uint32_t offset,
                      unsigned count,bool more,bool qualified,const char *query_text,bool busy) {
    char tracks[1600]="";size_t used=0;
    for(unsigned i=0;i<count;i++) {
        int n=snprintf(tracks+used,sizeof tracks-used,"%s{\"uri\":\"spotify:track:0000000000000000000000\",\"title\":\"Track %u\",\"artist\":\"Fixture\"}",i?",":"",offset+i+1);
        REQUIRE(n>0&&(size_t)n<sizeof tracks-used);used+=(size_t)n;
    }
    int n=snprintf(out,capacity,
        "{\"v\":7,\"ok\":true,\"accepted\":false,\"error\":null,\"state\":{"
        "\"phase\":\"%s\",\"busy\":%s,\"generation\":%" PRIu64 ",\"query\":\"%s\",\"offset\":%u,"
        "\"tracks\":[%s],\"has_more\":%s,\"error\":null,\"load_queued\":false,\"grant_present\":true,"
        "\"authorization\":{\"id\":0,\"phase\":\"complete\",\"phone_url\":\"\",\"remaining_ms\":0,\"cancelable\":false,\"step\":\"playback\"},"
        "\"paging_qualified\":%s,\"playback\":{\"phase\":\"idle\",\"generation\":7,\"pcm_samples\":0,\"pcm_nonzero\":0,"
        "\"sink_running\":false,\"failed\":false,\"control_pending\":false,\"join_complete\":false,\"load_pending\":false}}}",
        busy?(query_text[0]?"searching":"library_loading"):"ready",busy?"true":"false",generation,query_text,offset,tracks,
        more?"true":"false",qualified?"true":"false");
    REQUIRE(n>0&&(size_t)n<capacity);
}
static void inject_page(uint64_t generation,uint32_t offset,unsigned count,bool more,bool qualified,const char *query_text,bool busy) {
    char json[4096];page_json(json,sizeof json,generation,offset,count,more,qualified,query_text,busy);
    client.command=CAT_STATUS;REQUIRE(cat_parse(&client,json,strlen(json))==0);
    valid=true;page_visible=!busy;render();
}
static void tap(lv_obj_t *object) {
    lv_obj_send_event(object,LV_EVENT_PRESSED,NULL);lv_obj_send_event(object,LV_EVENT_CLICKED,NULL);
}
static void paging_parser(void) {
    cat_client parsed;cat_init(&parsed);parsed.command=CAT_STATUS;char json[4096];
    page_json(json,sizeof json,100,0,5,true,true,"fixture",false);REQUIRE(cat_parse(&parsed,json,strlen(json))==0);
    page_json(json,sizeof json,101,5,2,false,true,"fixture",false);REQUIRE(cat_parse(&parsed,json,strlen(json))==0);
    page_json(json,sizeof json,102,0,0,false,true,"missing",false);REQUIRE(cat_parse(&parsed,json,strlen(json))==0);
    page_json(json,sizeof json,103,0,5,false,false,"fixture",false);REQUIRE(cat_parse(&parsed,json,strlen(json))==0);
    page_json(json,sizeof json,103,1005,5,true,true,"fixture",false);REQUIRE(cat_parse(&parsed,json,strlen(json))==0);
    page_json(json,sizeof json,103,UINT32_MAX,5,true,true,"fixture",false);REQUIRE(cat_parse(&parsed,json,strlen(json))==0);
    page_json(json,sizeof json,103,5,5,false,false,"fixture",false);REQUIRE(cat_parse(&parsed,json,strlen(json))<0);
    page_json(json,sizeof json,103,0,5,true,false,"fixture",false);REQUIRE(cat_parse(&parsed,json,strlen(json))<0);
    page_json(json,sizeof json,103,3,5,true,true,"fixture",false);REQUIRE(cat_parse(&parsed,json,strlen(json))<0);
    page_json(json,sizeof json,103,0,2,true,true,"fixture",false);REQUIRE(cat_parse(&parsed,json,strlen(json))<0);
    page_json(json,sizeof json,103,0,5,true,true,"fixture",true);REQUIRE(cat_parse(&parsed,json,strlen(json))<0);
    page_json(json,sizeof json,0,0,0,false,true,"fixture",false);REQUIRE(cat_parse(&parsed,json,strlen(json))<0);
}
/* Exact native queued-Select shape: catalog window survives while the actual
 * Player is still Idle, unloaded and without PCM. This is not a Loading event. */
static void selection_json(char *out,size_t capacity,const char *phase,bool busy,
                           bool queued,bool accepted) {
    char tracks[1600]="";size_t used=0;
    for(unsigned i=0;i<5;i++) {
        int n=snprintf(tracks+used,sizeof tracks-used,
            "%s{\"uri\":\"spotify:track:%022u\",\"title\":\"Track %u\",\"artist\":\"Fixture\"}",
            i?",":"",6+i,6+i);
        REQUIRE(n>0&&(size_t)n<sizeof tracks-used);used+=(size_t)n;
    }
    int n=snprintf(out,capacity,
        "{\"v\":7,\"ok\":true,\"accepted\":%s,\"error\":null,\"state\":{"
        "\"phase\":\"%s\",\"busy\":%s,\"generation\":120,\"query\":\"fixture\",\"offset\":5,"
        "\"tracks\":[%s],\"has_more\":true,\"error\":null,\"load_queued\":%s,\"grant_present\":true,"
        "\"authorization\":{\"id\":0,\"phase\":\"complete\",\"phone_url\":\"\",\"remaining_ms\":0,\"cancelable\":false,\"step\":\"playback\"},"
        "\"paging_qualified\":true,\"playback\":{\"phase\":\"idle\",\"generation\":7,\"pcm_samples\":0,\"pcm_nonzero\":0,"
        "\"sink_running\":false,\"failed\":false,\"control_pending\":false,\"join_complete\":false,\"load_pending\":false}}}",
        accepted?"true":"false",phase,busy?"true":"false",tracks,queued?"true":"false");
    REQUIRE(n>0&&(size_t)n<capacity);
}
static void queued_selection_parser(void) {
    cat_client parsed;cat_init(&parsed);parsed.command=CAT_STATUS;char json[4096];
    const char *phases[]={"ready","load_queued","playback_complete"};
    for(unsigned i=0;i<sizeof phases/sizeof phases[0];i++) {
        selection_json(json,sizeof json,phases[i],true,true,false);
        REQUIRE(cat_parse(&parsed,json,strlen(json))==0);
        REQUIRE(parsed.state.busy&&parsed.state.load_queued&&parsed.state.paging_qualified);
        REQUIRE(parsed.state.offset==5&&parsed.state.count==5&&parsed.state.has_more);
        REQUIRE(!strcmp(parsed.state.playback.phase,"idle")&&!parsed.state.playback.load_pending);
    }
    /* Busy published rows are permitted solely for queued selection. */
    selection_json(json,sizeof json,"ready",true,false,false);
    REQUIRE(cat_parse(&parsed,json,strlen(json))<0);
    selection_json(json,sizeof json,"searching",true,true,false);
    REQUIRE(cat_parse(&parsed,json,strlen(json))<0);
    selection_json(json,sizeof json,"library_loading",true,true,false);
    REQUIRE(cat_parse(&parsed,json,strlen(json))<0);
    cat_cancel(&parsed);
}
static void queued_selection_widgets(void) {
    char json[4096];initial_pin();logout_pending=false;control_wait=CAT_STATUS;clear_page();
    inject_page(120,5,5,true,true,"fixture",false);
    selection_json(json,sizeof json,"ready",true,true,false);
    client.command=CAT_STATUS;REQUIRE(cat_parse(&client,json,strlen(json))==0);
    valid=true;render();
    REQUIRE(client.state.paging_qualified&&client.state.count==5&&client.state.offset==5);
    REQUIRE(client.state.busy&&client.state.load_queued&&!client.state.playback.load_pending);
    REQUIRE(!strcmp(client.state.playback.phase,"idle")&&!client.state.playback.pcm_samples&&!client.state.playback.pcm_nonzero);
    REQUIRE(!lv_obj_has_flag(stop_button,LV_OBJ_FLAG_HIDDEN)&&!lv_obj_has_state(stop_button,LV_STATE_DISABLED));
    REQUIRE(can_control(CAT_STOP)&&!can_select()&&!can_page(true)&&!can_page(false));
    REQUIRE(lv_obj_has_state(bar,LV_STATE_DISABLED)&&lv_obj_has_state(liked_songs,LV_STATE_DISABLED));
    for(unsigned i=0;i<5;i++) REQUIRE(lv_obj_has_state(rows[i],LV_STATE_DISABLED));
    tap(stop_button);
    int fd=receive_request("{\"v\":7,\"command\":\"stop\",\"instance_id\":\"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\",\"generation\":7}\n");
    REQUIRE(control_wait==CAT_STOP);
    selection_json(json,sizeof json,"ready",true,true,true);answer(fd,json);
    REQUIRE(control_wait==CAT_STOP&&client.accepted&&valid);
    REQUIRE(client.state.paging_qualified&&client.state.count==5&&client.state.offset==5&&client.state.generation==120);
    REQUIRE(lv_obj_has_state(stop_button,LV_STATE_DISABLED));
    begin(CAT_STATUS,NULL,0,0,0);
    fd=receive_request("{\"v\":7,\"command\":\"status\"}\n");
    selection_json(json,sizeof json,"ready",false,false,false);answer(fd,json);
    REQUIRE(control_wait==CAT_STATUS&&!client.state.busy&&!client.state.load_queued);
    REQUIRE(!strcmp(client.state.playback.phase,"idle")&&!client.state.playback.control_pending&&!client.state.playback.load_pending);
    REQUIRE(!client.state.playback.sink_running&&!client.state.playback.failed&&!client.state.playback.join_complete);
    REQUIRE(!client.state.playback.pcm_samples&&!client.state.playback.pcm_nonzero);
    REQUIRE(page_visible&&client.state.paging_qualified&&client.state.offset==5&&client.state.count==5&&client.state.generation==120);
    REQUIRE(!can_control(CAT_STOP)&&can_select()&&can_page(true)&&can_page(false));
    REQUIRE(!lv_obj_has_state(rows[0],LV_STATE_DISABLED)&&!lv_obj_has_state(next,LV_STATE_DISABLED));
}
static void paging_widgets(void) {
    char json[4096];initial_pin();logout_pending=false;control_wait=CAT_STATUS;clear_page();
    inject_page(100,0,5,true,true,"fixture",false);
    REQUIRE(lv_obj_has_state(previous,LV_STATE_DISABLED)&&!lv_obj_has_state(next,LV_STATE_DISABLED));
    REQUIRE(!strcmp(lv_label_get_text(page_label),"Results 1-5"));
    for(unsigned i=0;i<5;i++) REQUIRE(!lv_obj_has_flag(rows[i],LV_OBJ_FLAG_HIDDEN)&&!lv_obj_has_state(rows[i],LV_STATE_DISABLED));
    tap(next);int fd=receive_request("{\"v\":7,\"command\":\"search\",\"query\":\"fixture\",\"offset\":5,\"instance_id\":\"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\",\"generation\":100}\n");
    REQUIRE(lv_obj_has_state(next,LV_STATE_DISABLED)&&lv_obj_has_state(rows[0],LV_STATE_DISABLED));
    REQUIRE(can_control(CAT_STOP)&&can_logout());
    page_json(json,sizeof json,101,5,2,false,true,"fixture",false);answer(fd,json);
    REQUIRE(lv_obj_has_state(next,LV_STATE_DISABLED)&&!lv_obj_has_state(previous,LV_STATE_DISABLED));
    REQUIRE(!strcmp(lv_label_get_text(page_label),"Results 6-7"));
    tap(previous);fd=receive_request("{\"v\":7,\"command\":\"search\",\"query\":\"fixture\",\"offset\":0,\"instance_id\":\"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\",\"generation\":101}\n");
    page_json(json,sizeof json,102,0,5,true,true,"fixture",false);answer(fd,json);
    tap(rows[1]);fd=receive_request("{\"v\":7,\"command\":\"select\",\"generation\":102,\"index\":1}\n");
    page_json(json,sizeof json,102,0,5,true,true,"fixture",false);answer(fd,json);
    /* A press held across a newly published window must not select its row. */
    lv_obj_send_event(rows[0],LV_EVENT_PRESSED,NULL);inject_page(103,0,5,true,true,"fixture",false);
    lv_obj_send_event(rows[0],LV_EVENT_CLICKED,NULL);REQUIRE(!cat_busy(&client));
    lv_obj_send_event(next,LV_EVENT_PRESSED,NULL);snprintf(client.native_instance,sizeof client.native_instance,"%s","bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb");
    lv_obj_send_event(next,LV_EVENT_CLICKED,NULL);REQUIRE(!cat_busy(&client));initial_pin();
    inject_page(104,0,0,false,true,"missing",false);
    REQUIRE(!strcmp(lv_label_get_text(status_label),"No tracks found"));
    REQUIRE(lv_obj_has_state(next,LV_STATE_DISABLED)&&lv_obj_has_state(previous,LV_STATE_DISABLED));
    for(unsigned i=0;i<5;i++) REQUIRE(lv_obj_has_flag(rows[i],LV_OBJ_FLAG_HIDDEN));
    inject_page(105,0,0,false,false,"missing",true);
    REQUIRE(!strcmp(lv_label_get_text(status_label),"Searching...")&&!can_page(true)&&!can_select());
    REQUIRE(can_control(CAT_STOP)&&can_logout());
    tap(stop_button);fd=receive_request("{\"v\":7,\"command\":\"stop\",\"instance_id\":\"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\",\"generation\":7}\n");
    page_json(json,sizeof json,105,0,0,false,false,"missing",true);answer(fd,json);REQUIRE(control_wait==CAT_STATUS);
    tap(sign_out);fd=receive_request("{\"v\":7,\"command\":\"logout\",\"instance_id\":\"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\",\"generation\":7}\n");
    state_json(json,sizeof json,"signing_out",true,false,"closed",7,false,true,true,NULL);answer(fd,json);
    status_answer("signed_out",false,false,"closed",7,false,true);REQUIRE(!page_visible&&!rendered);
    initial_pin();inject_page(106,0,5,false,false,"fixture",false);
    REQUIRE(lv_obj_has_flag(previous,LV_OBJ_FLAG_HIDDEN)&&lv_obj_has_flag(next,LV_OBJ_FLAG_HIDDEN));
    REQUIRE(!strcmp(lv_label_get_text(page_label),"First 5 results")&&can_select());
    inject_page(106,UINT32_MAX,5,true,true,"fixture",false);
    REQUIRE(!can_page(true)&&can_page(false)&&client.state.has_more);
    REQUIRE(!strcmp(lv_label_get_text(page_label),"Results 4294967296-4294967300"));
    inject_page(106,0,5,false,false,"fixture",false);
    /* New query and Liked each start offset zero without navigation fences. */
    on_query("other");fd=receive_request("{\"v\":7,\"command\":\"search\",\"query\":\"other\",\"offset\":0}\n");REQUIRE(!page_visible);
    page_json(json,sizeof json,107,0,5,true,true,"other",false);answer(fd,json);
    tap(liked_songs);fd=receive_request("{\"v\":7,\"command\":\"saved_tracks\",\"offset\":0}\n");
    page_json(json,sizeof json,108,0,5,true,true,"",false);answer(fd,json);
    tap(next);fd=receive_request("{\"v\":7,\"command\":\"saved_tracks\",\"offset\":5,\"instance_id\":\"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\",\"generation\":108}\n");
    page_json(json,sizeof json,109,5,2,false,true,"",false);answer(fd,json);
    tap(previous);fd=receive_request("{\"v\":7,\"command\":\"saved_tracks\",\"offset\":0,\"instance_id\":\"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\",\"generation\":109}\n");
    page_json(json,sizeof json,110,0,5,true,true,"",false);answer(fd,json);
    /* Stop can preempt even an outstanding navigation socket, not just the
     * authoritative server's busy state after its accepted reply. */
    tap(next);int abandoned=receive_request("{\"v\":7,\"command\":\"saved_tracks\",\"offset\":5,\"instance_id\":\"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\",\"generation\":110}\n");
    REQUIRE(can_control(CAT_STOP)&&can_logout());tap(stop_button);
    REQUIRE(close(abandoned)==0);
    fd=receive_request("{\"v\":7,\"command\":\"stop\",\"instance_id\":\"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\",\"generation\":7}\n");
    page_json(json,sizeof json,110,0,5,true,true,"",false);answer(fd,json);REQUIRE(control_wait==CAT_STATUS);
    cat_client stale=client;
    REQUIRE(cat_begin(&stale,DISC_SPOTIFY_CATALOG_SOCKET,CAT_SAVED_TRACKS,NULL,15,110,0,sp_now_ms())<0);
    stale=client;REQUIRE(cat_begin(&stale,DISC_SPOTIFY_CATALOG_SOCKET,CAT_SAVED_TRACKS,NULL,5,109,0,sp_now_ms())<0);
    /* Recovery invalidates both the visible page and a held row gesture. */
    lv_obj_send_event(rows[0],LV_EVENT_PRESSED,NULL);status_answer("recovering",true,false,"closed",7,false,true);
    REQUIRE(!page_visible&&!rendered&&!row_gestures[0].pressed&&!can_page(false)&&!can_select());
}
int main(int argc,char **argv) {
    REQUIRE(argc==1||(argc==2&&!strcmp(argv[1],"/out")));
    recovery_parser();paging_parser();queued_selection_parser();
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
    paging_widgets();queued_selection_widgets();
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
    REQUIRE(control_wait==CAT_STATUS&&!logout_pending&&!page_visible&&!rendered&&!strcmp(client.native_instance,"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"));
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
    printf("{\"event\":\"resident_catalog_paging_controls_ui_fixture_summary\",\"success\":true,\"fixture_only\":true,\"checks\":%u,\"recovery_stop\":true,\"recovery_logout\":true,\"stale_control_rejected\":true,\"old_wait_cleared\":true,\"normal_auth_gates_preserved\":true,\"adjacent_next_previous_select\":true,\"pending_catalog_interrupts\":true,\"stale_catalog_gesture_rejected\":true,\"terminal_empty_distinct_from_loading\":true,\"legacy_first_five_preserved\":true,\"qualified_queued_selection_stop\":true,\"qualified_catalog_fetch_rejected\":true,\"queued_selection_cancelled_to_idle\":true,\"bounded_visible_rows\":5,\"socket_removed\":true,\"synthetic_service_only\":true,\"production_evdev_qualified\":false,\"real_authentication_qualified\":false,\"real_pcm_qualified\":false,\"hardware_actions\":0}\n",recovery_checks);
    return 0;
}
