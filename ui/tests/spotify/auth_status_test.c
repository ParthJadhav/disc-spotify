/* Parse the exact default STATUS fixtures also asserted by native Rust tests.
 * Host only: no socket, account, device or UI rendering. */
#include "catalog_ipc.c"
#include <stdlib.h>

int main(int argc, char **argv) {
    if(argc != 3) return 2;
    for(int i=1; i<argc; i++) {
        FILE *file=fopen(argv[i],"rb");
        if(!file) return 2;
        char bytes[CAT_RESPONSE_MAX];
        size_t length=fread(bytes,1,sizeof bytes,file);
        int extra=fgetc(file); fclose(file);
        if(extra!=EOF || !length) return 2;
        cat_client client; cat_init(&client);client.page_size=5;client.command=CAT_STATUS;
        if(cat_parse(&client,bytes,length) || !client.ok || client.accepted
           || strcmp(client.state.phase,"signed_out") || client.state.grant_present
           || client.state.busy || client.state.error[0] || client.state.authorization.id
           || strcmp(client.state.authorization.phase,"idle")) {
            fprintf(stderr,"signed-out STATUS rejected: %s\n",argv[i]);return 1;
        }
    }
    puts("auth STATUS: refused and logout_failed default fixtures parse as signed out");
    return 0;
}
