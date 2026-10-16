/* Host-only: the a715 volume-reply validator, compiled from the shipping overlay/ipc.c bytes between its single
 * BEGIN/END a715-volume-reply markers. Frames follow wired-route/SOURCE-MAP.md ("a715000C<VVVV>", %04X of a byte). */
#include <stdio.h>
#include <string.h>
#include "volume_reply.inc"
static int checks, failures;
#define CHECK(c, ...) do { checks++; if(!(c)) { failures++; printf("FAIL: "); printf(__VA_ARGS__); printf("\n"); } } while(0)
static int v(const char *frame) { return a715_volume(frame, (int)strlen(frame)); }
int main(void) {
    CHECK(v("a715000C0032") == 50, "volume 50");
    CHECK(v("a715000C0000") == 0, "volume 0 is a value, not malformed");
    CHECK(v("a715000C00FF") == 255, "the largest byte");
    CHECK(v("a715000c003f") == 63, "lowercase hex accepted");
    CHECK(v("a715000C0032junk") == 50, "trailing bytes after the 12-char frame ignored (only chars 8-11 are the value)");
    static const char *bad[] = { "a715000C0100", "a715000CFFFF", "a715000D0032", "a7150010003200", "a715000C00G1",
                                 "a715000C003", "a714000C0032", "a705000C0032", "A715000C0032", "a715000C 032" };
    for(unsigned i = 0; i < sizeof bad / sizeof bad[0]; i++) CHECK(v(bad[i]) == -1, "refused: %s", bad[i]);
    CHECK(a715_volume("a715000C0032", 11) == -1, "short frame (n < 12) refused");
    printf("a715 volume reply checks %d, failures %d. %s\n", checks, failures, failures ? "FAIL" : "PASS");
    return failures ? 1 : 0;
}
