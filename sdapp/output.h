// SPDX-License-Identifier: MIT
#pragma once
#include <stdint.h>

int output_start(void);
int output_write(const int16_t *pcm, unsigned frames);
int output_flush(void);
int output_stop(int drain);
