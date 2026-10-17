/* Compiled only for MIPS FP64. Read the current state; never change it. */
#include <sys/prctl.h>
int disc_get_fp_mode(void) { return prctl(46 /* PR_GET_FP_MODE */, 0, 0, 0, 0); }
unsigned disc_get_fcsr(void) {
    unsigned value;
    __asm__ volatile ("cfc1 %0, $31" : "=r" (value));
    return value;
}
