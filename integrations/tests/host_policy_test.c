/* SPDX-License-Identifier: GPL-3.0-or-later */
#include "spotidisc_host.h"
#include <assert.h>
int main(void) {
    assert(!sp_host_can_acquire(0));
    for(int ready = 0; ready < 2; ready++)
    for(int mode = -1; mode <= 6; mode++)
    for(int switching = 0; switching < 2; switching++)
    for(int output = 0; output < 2; output++)
    for(int receiver = 0; receiver < 2; receiver++) {
        sp_host_state s = {ready, mode, switching, output, receiver};
        assert(sp_host_can_acquire(&s) == (ready && mode == 0 && !switching && !output && !receiver));
    }
    for(int valid = 0; valid < 2; valid++)
    for(int pinned = 0; pinned < 2; pinned++)
    for(int owns = 0; owns < 2; owns++)
        assert(sp_host_native_free(valid, pinned, owns) == (valid && pinned && !owns));
    return 0;
}
