// SPDX-License-Identifier: MIT
#include <errno.h>
#include <stdio.h>
#include <sys/ioctl.h>
#include <sound/asound.h>
#include <asoundlib.h>
#include <disc_hw.h>
#include "output.h"

#ifndef VOLUME_PATH
#define VOLUME_PATH "/run/disc-spotify/volume"
#endif

static disc_hw_audio *dac;
static struct pcm *device;
static int volume;
static unsigned refresh;

static int set_volume(void) {
    FILE *in = fopen(VOLUME_PATH, "r");
    int level = 15;
    if (in) {
        if (fscanf(in, "%3d", &level) != 1 || level < 0 || level > 100) level = 15;
        fclose(in);
    }
    if (level == volume) return 0;
    // Higher hardware codes are quieter. Leave headroom even at the highest setting.
    unsigned attenuation = level ? 120 - level : 255;
    if (disc_hw_audio_set_attenuation(dac, attenuation, attenuation)) return -1;
    volume = level;
    return 0;
}

static int open_pcm(void) {
    struct pcm_config config = {
        .channels = 2, .rate = 44100, .format = PCM_FORMAT_S32_LE,
        .period_size = 882, .period_count = 4, .start_threshold = 1,
    };
    device = pcm_open(DISC_HW_PCM_CARD, DISC_HW_PCM_DEVICE, PCM_OUT, &config);
    return device && pcm_is_ready(device) ? 0 : -1;
}

int output_start(void) {
    volume = -1;
    refresh = 0;
    if (disc_hw_audio_open(&dac, 44100)) return -1;
    return set_volume() || open_pcm() || disc_hw_audio_set_mute(dac, 0);
}

int output_write(const int16_t *pcm, unsigned frames) {
    int32_t samples[2048];
    if (frames > 1024 || !device) return -1;
    if (refresh >= 4410) {
        refresh = 0;
        if (set_volume()) return -1;
    }
    refresh += frames;
    for (unsigned i = 0; i < frames * 2; ++i)
        samples[i] = volume ? (int32_t)pcm[i] * 65536 : 0;
    for (unsigned offset = 0; offset < frames;) {
        int n = pcm_writei(device, samples + 2 * offset, frames - offset);
        // Bundled tinyalsa 1.1.1 returns zero for a complete first blocking write.
        if (n == 0) return 0;
        if (n < 0 || (unsigned)n > frames - offset) return -1;
        offset += n;
    }
    return 0;
}

int output_flush(void) {
    if (!device) return -1;
    pcm_close(device);
    return open_pcm();
}

int output_stop(int drain) {
    int status = 0;
    if (device) {
        if (drain && ioctl(pcm_get_file_descriptor(device), SNDRV_PCM_IOCTL_DRAIN) < 0 &&
            errno != EBADFD) status = -1;
        pcm_close(device);
        device = NULL;
    }
    if (dac) {
        disc_hw_audio_set_mute(dac, 1);
        disc_hw_audio_close(dac);
        dac = NULL;
    }
    return status;
}
