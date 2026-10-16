/* SPDX-License-Identifier: GPL-3.0-or-later */
/* Host test only: the shipping lv_conf.h unchanged, minus the Linux evdev input driver
 * (no touch device on the host; the test sends LVGL events to the built objects directly). */
#include LV_SHIPPING_CONF
#undef LV_USE_EVDEV
#define LV_USE_EVDEV 0
