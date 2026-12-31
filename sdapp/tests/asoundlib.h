#pragma once
struct pcm { int unused; };
enum { PCM_OUT, PCM_FORMAT_S32_LE };
struct pcm_config { unsigned channels, rate, format, period_size, period_count, start_threshold; };
struct pcm *pcm_open(unsigned, unsigned, unsigned, struct pcm_config *);
int pcm_is_ready(struct pcm *);
int pcm_close(struct pcm *);
int pcm_get_file_descriptor(struct pcm *);
int pcm_writei(struct pcm *, const void *, unsigned);
