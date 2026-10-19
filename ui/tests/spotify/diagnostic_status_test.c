/* Shared native v8.8 fixtures through the CURRENT strict parser. */
#include "catalog_ipc.c"
#include <stdlib.h>

int main(int argc,char **argv) {
    if(argc!=2) return 2;
    const char *cases[]={"recovery-no_network","recovery-clock","recovery-dns","recovery-unreachable",
        "recovery-rate_limited","recovery-server_error","recovery-session_lost","recovery-unknown",
        "playback-helper","playback-decoder","playback-sink","playback-network","playback-unavailable","playback-unknown"};
    for(size_t i=0;i<sizeof cases/sizeof cases[0];i++) for(int detail=0;detail<2;detail++) {
        char path[4096],bytes[CAT_RESPONSE_MAX];
        snprintf(path,sizeof path,"%s/%s-%s.json",argv[1],cases[i],detail?"detail":"default");
        FILE *file=fopen(path,"rb");if(!file)return 2;
        size_t length=fread(bytes,1,sizeof bytes,file);int extra=fgetc(file);fclose(file);
        if(extra!=EOF||!length)return 2;
        cat_client client;cat_init(&client);client.command=CAT_STATUS;client.page_size=20;
        client.recovery_retry_capable=true;client.wifi_resume_capable=true;
        int parsed=cat_parse(&client,bytes,length);
        if((!detail&&(parsed||!client.ok||client.accepted))||(detail&&!parsed)) {
            fprintf(stderr,"diagnostic STATUS compatibility failed: %s\n",path);return 1;
        }
    }
    puts("diagnostic STATUS: all 14 native default fixtures accepted; detail requires a future parser");
    return 0;
}
