/*
 * Pictures and how they get to the panel. Shared by the startup program and
 * Xorg, and written against the kernel alone because the former has no libraries.
 */
#ifndef DISPLAY_H
#define DISPLAY_H

#include <drm/drm.h>
#include <drm/drm_mode.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

/* The OnePlus panel can lose half the loader and then go black even when
 * both pipes report success. Use the full-width path for normal boots. */
#ifndef TABULA_SPLIT_DISPLAY
#define TABULA_SPLIT_DISPLAY 0
#endif
#define TRANSFER_SECONDS (TABULA_SPLIT_DISPLAY ? 0.0075 : 0.0095)

struct area {
    int left, top, right, bottom;
};

struct framebuffer {
    uint32_t id, handle;
    int stride;
    size_t size;
    uint32_t *pixels;
};

/* Makes a black picture the display can show. */
bool framebuffer_create(int display, int width, int height,
                        struct framebuffer *framebuffer);

/* Gives access to the pixels of a picture made by this process. */
uint32_t *framebuffer_map(int display, uint32_t handle, size_t size);

void framebuffer_free(int display, struct framebuffer *framebuffer);

/* The panel keeps its own copy, so it has to be sent whatever changed. */
int framebuffer_send(int display, uint32_t id, struct area area);

/*
 * Shows a picture, optionally testing two of the display's pipes.
 *
 * A pipe handles one pixel per clock tick, at most 514 million a second, so one
 * needs 8.9 ms for the whole screen. The panel redraws itself in 8.3 ms. It used
 * to overtake every picture on its way, which tore it half way down and garbled
 * a line there. Two pipes, half the width each, are done in 6.7 ms.
 */
int display_show(int display, const struct drm_mode_crtc *wanted);

/* Shows another picture of the same size in place of the last one. */
int display_swap(int display, uint32_t id);

/* How many pipes the picture goes through; 0 if the driver decides. */
int display_pipes(void);

#endif
