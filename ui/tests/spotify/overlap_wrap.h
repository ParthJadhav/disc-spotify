/* SPDX-License-Identifier: GPL-3.0-or-later */
/* make sanitize: force-included (-include) into every sanitized test. The DISC's libc formats in place, so an snprintf whose
 * destination overlaps one of its %s sources (catalog_ipc.c once copied c->path onto itself) empties it there while
 * macOS tolerates it. Every snprintf here asserts that its destination overlaps no %s argument, then poisons the
 * destination before formatting, as an in-place libc would, so aliasing is caught two ways. Adapted from the ui-detail
 * review probe. */
#ifndef OVERLAP_WRAP_H
#define OVERLAP_WRAP_H
#include <stdio.h>
#include <stdarg.h>
#include <string.h>
#include <stdlib.h>
#include <stdint.h>
#include <stddef.h>
static unsigned long overlap_calls;
static int checked_snprintf(const char *file, int line, char *dst, size_t size, const char *fmt, ...) {
    overlap_calls++;
    va_list ap, cp; va_start(ap, fmt); va_copy(cp, ap);
    for(const char *f = fmt; *f; f++) {
        if(*f != '%') continue;
        f++;
        if(*f == '%') continue;
        while(strchr("-+ #0'", *f)) f++;
        if(*f == '*') { (void)va_arg(cp, int); f++; } else while(*f >= '0' && *f <= '9') f++;
        if(*f == '.') { f++; if(*f == '*') { (void)va_arg(cp, int); f++; } else while(*f >= '0' && *f <= '9') f++; }
        int len = 0; /* 0 int, 1 long, 2 long long, 3 size_t, 4 intmax, 5 ptrdiff */
        if(*f == 'h') { f++; if(*f == 'h') f++; }
        else if(*f == 'l') { f++; len = 1; if(*f == 'l') { f++; len = 2; } }
        else if(*f == 'z') { f++; len = 3; } else if(*f == 'j') { f++; len = 4; } else if(*f == 't') { f++; len = 5; }
        else if(*f == 'q') { f++; len = 2; }
        switch(*f) {
        case 's': {
            const char *s = va_arg(cp, const char *);
            if(s && size) {
                size_t n = strlen(s) + 1;
                uintptr_t a0 = (uintptr_t)s, a1 = a0 + n, d0 = (uintptr_t)dst, d1 = d0 + size;
                if(a0 < d1 && d0 < a1) { fprintf(stderr, "OVERLAP: snprintf at %s:%d dst %p[%zu] overlaps %%s arg %p[%zu] fmt \"%s\"\n", file, line, (void*)dst, size, (void*)s, n, fmt); abort(); }
            }
            break; }
        case 'c': case 'd': case 'i': case 'u': case 'x': case 'X': case 'o':
            if(len == 0) (void)va_arg(cp, int); else if(len == 1) (void)va_arg(cp, long); else if(len == 2) (void)va_arg(cp, long long);
            else if(len == 3) (void)va_arg(cp, size_t); else if(len == 4) (void)va_arg(cp, intmax_t); else (void)va_arg(cp, ptrdiff_t);
            break;
        case 'p': (void)va_arg(cp, void *); break;
        case 'f': case 'g': case 'e': case 'F': case 'G': case 'E': case 'a': case 'A': (void)va_arg(cp, double); break;
        default: fprintf(stderr, "overlap_wrap: unknown conversion %%%c in \"%s\" at %s:%d\n", *f, fmt, file, line); abort();
        }
    }
    va_end(cp);
    if(size) memset(dst, 0x5A, size);   /* poison: an aliased source would now read garbage */
    int r = vsnprintf(dst, size, fmt, ap); va_end(ap); return r;
}
#define snprintf(...) checked_snprintf(__FILE__, __LINE__, __VA_ARGS__)
#endif
