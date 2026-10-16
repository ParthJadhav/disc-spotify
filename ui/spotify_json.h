/* SPDX-License-Identifier: GPL-3.0-or-later */
#ifndef DISC_SPOTIFY_JSON_H
#define DISC_SPOTIFY_JSON_H
#define JSMN_STATIC
#define JSMN_STRICT
#include "jsmn.h"
#include <stdbool.h>
#include <stdint.h>
#include <string.h>

static int hex4(const char *p) {
    int value = 0;
    for(int i=0; i<4; i++) {
        unsigned char ch = (unsigned char)p[i];
        int digit = ch >= '0' && ch <= '9' ? ch-'0' : ch >= 'a' && ch <= 'f' ? ch-'a'+10 : ch >= 'A' && ch <= 'F' ? ch-'A'+10 : -1;
        if(digit < 0) return -1;
        value = value*16 + digit;
    }
    return value;
}
/* Decode/validate UTF-8 and JSON escapes. Controls become spaces for LVGL labels.
 * Reject overflow instead of silently accepting a different or truncated state. */
static int text(const char *js, const jsmntok_t *t, char *out, size_t cap) {
    if(t->type != JSMN_STRING) return -1;
    size_t used = 0;
    for(int i=t->start; i<t->end;) {
        uint32_t cp = (unsigned char)js[i++];
        if(cp == '\\') {
            if(i == t->end) return -1;
            char escape = js[i++];
            if(escape == 'u') {
                if(t->end-i < 4) return -1;
                int value = hex4(js+i); if(value < 0) return -1;
                i += 4; cp = (uint32_t)value;
                if(cp >= 0xd800 && cp <= 0xdbff) {
                    if(t->end-i < 6 || js[i] != '\\' || js[i+1] != 'u') return -1;
                    int low = hex4(js+i+2); if(low < 0xdc00 || low > 0xdfff) return -1;
                    cp = 0x10000 + ((cp-0xd800)<<10) + (uint32_t)(low-0xdc00); i += 6;
                } else if(cp >= 0xdc00 && cp <= 0xdfff) return -1;
            } else if(escape == 'n') cp = '\n';
            else if(escape == 'r') cp = '\r';
            else if(escape == 't') cp = '\t';
            else if(escape == 'b') cp = '\b';
            else if(escape == 'f') cp = '\f';
            else if(escape == '"' || escape == '\\' || escape == '/') cp = (unsigned char)escape;
            else return -1;
        } else if(cp >= 0x80) {
            int following; uint32_t minimum;
            if(cp >= 0xc2 && cp <= 0xdf) { following=1; minimum=0x80; cp &= 31; }
            else if(cp >= 0xe0 && cp <= 0xef) { following=2; minimum=0x800; cp &= 15; }
            else if(cp >= 0xf0 && cp <= 0xf4) { following=3; minimum=0x10000; cp &= 7; }
            else return -1;
            if(t->end-i < following) return -1;
            for(int j=0; j<following; j++) { unsigned char ch=(unsigned char)js[i++]; if((ch&0xc0)!=0x80) return -1; cp=(cp<<6)|(ch&63); }
            if(cp < minimum || cp > 0x10ffff || (cp >= 0xd800 && cp <= 0xdfff)) return -1;
        } else if(cp < 0x20) return -1;
        if(cp < 0x20 || cp == 0x7f) cp = ' ';
        size_t n=cp<0x80?1:cp<0x800?2:cp<0x10000?3:4;
        if(used+n >= cap) return -1;
        if(n==1) out[used++]=(char)cp;
        else {
            if(n==2) out[used++]=(char)(0xc0|(cp>>6));
            else if(n==3) { out[used++]=(char)(0xe0|(cp>>12)); out[used++]=(char)(0x80|((cp>>6)&63)); }
            else { out[used++]=(char)(0xf0|(cp>>18)); out[used++]=(char)(0x80|((cp>>12)&63)); out[used++]=(char)(0x80|((cp>>6)&63)); }
            out[used++]=(char)(0x80|(cp&63));
        }
    }
    out[used]=0;
    return 0;
}
static bool equal(const char *js, const jsmntok_t *t, const char *value) {
    return t->end-t->start == (int)strlen(value) && !memcmp(js+t->start,value,strlen(value));
}
static int number(const char *js, const jsmntok_t *t, uint32_t *out) {
    if(t->type != JSMN_PRIMITIVE || t->end <= t->start) return -1;
    if(t->end-t->start > 1 && js[t->start]=='0') return -1;
    uint32_t value=0;
    for(int i=t->start;i<t->end;i++) { unsigned char ch=(unsigned char)js[i]; if(ch<'0'||ch>'9'||value>(UINT32_MAX-(ch-'0'))/10) return -1; value=value*10+(ch-'0'); }
    *out=value; return 0;
}
static int boolean(const char *js,const jsmntok_t *t,bool *out) {
    if(t->type!=JSMN_PRIMITIVE) return -1;
    if(equal(js,t,"true")) { *out=true; return 0; }
    if(equal(js,t,"false")) { *out=false; return 0; }
    return -1;
}
static int raw_start(const jsmntok_t *t) { return t->start-(t->type==JSMN_STRING); }
static int raw_end(const jsmntok_t *t) { return t->end+(t->type==JSMN_STRING); }
static bool gap(const char *js, int from, int to, char required) {
    bool found=false;
    for(int i=from;i<to;i++) {
        char ch=js[i];
        if(ch==' '||ch=='\n'||ch=='\r'||ch=='\t') continue;
        if(ch!=required || found) return false;
        found=true;
    }
    return required ? found : !found;
}
/* jsmn tokenizes but isn't a full grammar validator. Check separators explicitly. */
static int fields(const char *js,const jsmntok_t *tk,int nt,int object,const char *const *names,int count,int *values) {
    if(object<0||object>=nt||tk[object].type!=JSMN_OBJECT||tk[object].size!=count) return -1;
    unsigned seen=0; int previous=tk[object].start+1, index=object+1;
    for(int pair=0;pair<count;pair++) {
        if(index+1>=nt||tk[index].type!=JSMN_STRING) return -1;
        if(!gap(js,previous,raw_start(&tk[index]),pair?',':0)) return -1;
        int key=index++, value=index;
        if(!gap(js,raw_end(&tk[key]),raw_start(&tk[value]),':')) return -1;
        int field=-1;
        for(int j=0;j<count;j++) if(equal(js,&tk[key],names[j])) { field=j; break; }
        if(field<0||(seen&(1u<<field))) return -1;
        seen |= 1u<<field; values[field]=value;
        previous=raw_end(&tk[value]);
        index=value+1;
        while(index<nt&&tk[index].start<tk[value].end) index++;
    }
    return gap(js,previous,tk[object].end-1,0) ? 0 : -1;
}

/* Same 128-bit base62 overflow policy as librespot's SpotifyId parser, without
 * compiler-dependent __int128 support on the DISC. Fixed 16-byte accumulator. */
static bool track_uri(const char *uri) {
    if(!uri||strnlen(uri,37)!=36||memcmp(uri,"spotify:track:",14)) return false;
    unsigned char id[16]={0};
    for(int i=14;i<36;i++) {
        unsigned char ch=(unsigned char)uri[i];
        unsigned carry;
        if(ch>='0'&&ch<='9') carry=ch-'0';
        else if(ch>='a'&&ch<='z') carry=ch-'a'+10;
        else if(ch>='A'&&ch<='Z') carry=ch-'A'+36;
        else return false;
        for(int j=15;j>=0;j--) { unsigned n=id[j]*62u+carry; id[j]=(unsigned char)n; carry=n>>8; }
        if(carry) return false;
    }
    return true;
}

#endif
