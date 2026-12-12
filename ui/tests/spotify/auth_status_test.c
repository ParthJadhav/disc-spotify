/* Parse the exact STATUS fixtures also asserted by native Rust tests: the default (plain signed-out) replies and the
 * opted-in ("auth_reason":1) replies that carry the refusal reason. Host only: no socket, account, device or UI rendering. */
#include "catalog_ipc.c"
#include <stdlib.h>

static int parse_file(const char *path, bool opted, const char *reason, bool quiet) {
    FILE *file=fopen(path,"rb");
    if(!file) return 2;
    char bytes[CAT_RESPONSE_MAX];
    size_t length=fread(bytes,1,sizeof bytes,file);
    int extra=fgetc(file); fclose(file);
    if(extra!=EOF || !length) return 2;
    cat_client client; cat_init(&client);client.page_size=5;client.command=CAT_STATUS;client.status_auth_reason=opted;
    if(cat_parse(&client,bytes,length) || !client.ok || client.accepted
       || strcmp(client.state.phase,"signed_out") || client.state.grant_present
       || client.state.busy || strcmp(client.state.error,reason) || client.state.authorization.id
       || strcmp(client.state.authorization.phase,"idle")) {
        if(!quiet) fprintf(stderr,"signed-out STATUS rejected (%s): %s\n",opted?"opted in":"default",path);
        return 1;
    }
    return 0;
}

int main(int argc, char **argv) {
    /* refused-default logout-default refused-opt-in logout-opt-in */
    if(argc != 5) return 2;
    int r;
    if((r=parse_file(argv[1],false,"",false))||(r=parse_file(argv[2],false,"",false))) return r;
    if((r=parse_file(argv[3],true,"credentials_refused",false))||(r=parse_file(argv[4],true,"logout_failed",false))) return r;
    /* without the opt-in, a reply that carries a reason must be refused */
    if(parse_file(argv[3],false,"credentials_refused",true)==0) {fputs("reason accepted without opt-in\n",stderr);return 1;}
    puts("auth STATUS: default fixtures parse as plain signed out; opted-in fixtures carry their reason; no reason without opt-in");
    return 0;
}
