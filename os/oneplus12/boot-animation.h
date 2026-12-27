/*
 * The falling TABULA blocks shown while the phone starts.
 *
 * The startup program draws them until Xorg needs the display, and Xorg carries
 * on from the same moment until Home is ready. HANDOVER is how the two agree.
 */
#ifndef BOOT_ANIMATION_H
#define BOOT_ANIMATION_H

#include <stdatomic.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#define HANDOVER "/dev/tabula-loader"

struct handover {
    atomic_int wanted;      /* Xorg is waiting for the display */
    atomic_int given;       /* the startup program has stopped using it */
    atomic_int taken;       /* Xorg is showing its own picture */
    _Atomic double seconds; /* how far the animation got */
};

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

struct animation {
    uint32_t *screen;
    int stride;
    int left, top, width, height; /* the board's place on the screen */
    int cell, pitch, gap;
    double scale;
    uint32_t *empty;
    uint32_t *shown;
    uint32_t *next;
    unsigned char *block;
};

/* Draws everything that stays still. The screen must be cleared by the caller. */
bool animation_start(struct animation *animation, uint32_t *screen, int stride,
                     int width, int height);

/*
 * Draws one moment, with the blocks faded out by 0 to 1. Returns false if the
 * screen already looked like that.
 */
bool animation_draw(struct animation *animation, double seconds, double fade,
                    struct area *changed);

/* How long the blocks take to spell the word once and clear. */
double animation_length(void);

void animation_end(struct animation *animation);

#endif
