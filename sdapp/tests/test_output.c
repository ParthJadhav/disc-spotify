// SPDX-License-Identifier: MIT
// Tinyalsa 1.1.1 reports a successful first blocking write as zero. Subsequent
// writes can return a frame count. Stub only the physical PCM and DAC endpoints.
#include <assert.h>
#include <stdint.h>
#include <stdio.h>
#include <asoundlib.h>
#include <disc_hw.h>
#include "../output.h"

static struct pcm sink;
static disc_hw_audio dac;
static int result, calls, silent;
int disc_hw_audio_open(disc_hw_audio **out, unsigned rate) {
    assert(rate == 44100);
    *out = &dac;
    return 0;
}
int disc_hw_audio_set_attenuation(disc_hw_audio *session, unsigned l, unsigned r) {
    assert(session == &dac && l == r && l == (silent ? 255u : 105u));
    return 0;
}
int disc_hw_audio_set_mute(disc_hw_audio *session, int mute) {
    assert(session == &dac && (mute == 0 || mute == 1));
    return 0;
}
void disc_hw_audio_close(disc_hw_audio *session) { assert(session == &dac); }
struct pcm *pcm_open(unsigned card, unsigned dev, unsigned flags, struct pcm_config *c) {
    assert(!card && dev == 3 && flags == PCM_OUT);
    assert(c->channels == 2 && c->rate == 44100 && c->format == PCM_FORMAT_S32_LE);
    return &sink;
}
int pcm_is_ready(struct pcm *p) { return p == &sink; }
int pcm_close(struct pcm *p) { assert(p == &sink); return 0; }
int pcm_get_file_descriptor(struct pcm *p) { (void)p; return -1; }
int pcm_writei(struct pcm *p, const void *data, unsigned n) {
    const int32_t *s = data;
    assert(p == &sink && n == 2u - calls);
    assert(s[0] == (silent ? 0 : calls ? -65536 : INT32_MIN));
    assert(s[1] == (silent ? 0 : calls ? 65536 : 32767 * 65536));
    ++calls;
    return result;
}
int main(void) {
    const int16_t input[] = {-32768, 32767, -1, 1};
    assert(!output_start());
    assert(!output_write(input, 2) && calls == 1);
    assert(!output_flush());
    calls = 0;
    result = 1;
    assert(!output_write(input, 2) && calls == 2);
    calls = 0;
    result = -1;
    assert(output_write(input, 2) < 0);
    assert(!output_stop(0));
    FILE *volume = fopen("volume", "w");
    assert(volume && fprintf(volume, "0\n") == 2 && !fclose(volume));
    silent = 1;
    result = calls = 0;
    assert(!output_start() && !output_write(input, 2) && calls == 1);
    assert(!output_stop(0));
    return 0;
}
