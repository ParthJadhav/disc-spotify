#pragma once
enum { DISC_HW_PCM_CARD = 0, DISC_HW_PCM_DEVICE = 3 };
typedef struct { int unused; } disc_hw_audio;
int disc_hw_audio_open(disc_hw_audio **, unsigned);
int disc_hw_audio_set_attenuation(disc_hw_audio *, unsigned, unsigned);
int disc_hw_audio_set_mute(disc_hw_audio *, int);
void disc_hw_audio_close(disc_hw_audio *);
