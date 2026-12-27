/*
 * Loaded into Xorg with LD_PRELOAD on the OnePlus 12.
 *
 * Display: Xorg 21.1's modesetting driver only sets up RandR atoms for range and enum
 * connector properties, but looks through every property on each write. The
 * bitmask properties msm_drm adds therefore crash it with a NULL dereference,
 * and it also writes initial values back to private properties such as
 * RETIRE_FENCE. Reporting only standard DRM properties avoids both.
 *
 * Speed: the panel keeps its own copy of the picture, so every change has to be
 * sent to it, and the kernel call that does so waits up to one refresh. Xorg
 * makes that call after each batch of drawing requests, which slows programs
 * that draw in small pieces to a crawl. Send updates from a separate thread and
 * merge the ones that arrive while another is on its way.
 *
 * Starting up: the boot animation keeps playing on a picture of its own while
 * Xorg and the desktop draw on theirs. The panel switches to the desktop once
 * Home has been drawn, so nothing half-finished is ever visible.
 *
 * Touch: the panel reports BTN_TOOL_FINGER, which makes the evdev driver treat
 * it as a laptop touchpad. The kernel marks it as a direct device, so hide that
 * one key and let the driver configure a touchscreen.
 */
#define _GNU_SOURCE
#include "boot-animation.h"

#include <dlfcn.h>
#include <drm/drm.h>
#include <drm/drm_mode.h>
#include <fcntl.h>
#include <linux/input.h>
#include <math.h>
#include <pthread.h>
#include <signal.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <string.h>
#include <sys/mman.h>
#include <time.h>
#include <unistd.h>

/* Leading fields of libdrm's drmModePropertyRes, which are stable ABI. */
struct property {
    uint32_t id;
    uint32_t flags;
    char name[32];
};

static const char *const standard[] = {
    "ACTIVE", "CRTC_H", "CRTC_ID", "CRTC_W", "CRTC_X", "CRTC_Y", "CTM",
    "DEGAMMA_LUT", "DEGAMMA_LUT_SIZE", "DPMS", "EDID", "FB_DAMAGE_CLIPS",
    "FB_ID", "GAMMA_LUT", "GAMMA_LUT_SIZE", "IN_FENCE_FD", "IN_FORMATS",
    "MODE_ID", "OUT_FENCE_PTR", "PATH", "SRC_H", "SRC_W", "SRC_X", "SRC_Y",
    "TILE", "VRR_ENABLED", "link-status", "non-desktop", "type", "vrr_capable",
};

struct property *drmModeGetProperty(int fd, uint32_t id) {
    static struct property *(*get)(int, uint32_t);
    static void (*release)(struct property *);
    if (get == NULL) {
        get = dlsym(RTLD_NEXT, "drmModeGetProperty");
        release = dlsym(RTLD_NEXT, "drmModeFreeProperty");
    }
    if (get == NULL || release == NULL) {
        return NULL;
    }
    struct property *property = get(fd, id);
    if (property == NULL) {
        return NULL;
    }
    for (size_t index = 0; index < sizeof(standard) / sizeof(standard[0]); index++) {
        if (strncmp(property->name, standard[index], sizeof(property->name)) == 0) {
            return property;
        }
    }
    release(property);
    return NULL;
}

int libevdev_has_event_code(const void *device, unsigned int type, unsigned int code) {
    static int (*has_code)(const void *, unsigned int, unsigned int);
    static int (*has_property)(const void *, unsigned int);
    if (has_code == NULL) {
        void *library = dlopen("libevdev.so.2", RTLD_LAZY);
        if (library != NULL) {
            has_property = dlsym(library, "libevdev_has_property");
            has_code = dlsym(library, "libevdev_has_event_code");
        }
    }
    if (has_code == NULL || has_property == NULL) {
        return 0;
    }
    if (type == EV_KEY && code == BTN_TOOL_FINGER
        && has_property(device, INPUT_PROP_DIRECT)) {
        return 0;
    }
    return has_code(device, type, code);
}

static double now(void) {
    struct timespec time;
    clock_gettime(CLOCK_MONOTONIC, &time);
    return time.tv_sec + time.tv_nsec / 1e9;
}

static bool start_thread(void *(*run)(void *)) {
    /* Xorg expects its timer and I/O signals on the main thread. */
    sigset_t all, previous;
    pthread_t thread;
    sigfillset(&all);
    pthread_sigmask(SIG_SETMASK, &all, &previous);
    bool started = pthread_create(&thread, NULL, run, NULL) == 0;
    pthread_sigmask(SIG_SETMASK, &previous, NULL);
    return started;
}

/* libdrm's drmModeClip */
struct clip {
    uint16_t x1, y1, x2, y2;
};

static struct {
    pthread_mutex_t lock;
    pthread_cond_t requested;
    int (*send)(int, uint32_t, struct clip *, uint32_t);
    bool pending;
    int fd;
    uint32_t framebuffer;
    struct clip area;
} update = {.lock = PTHREAD_MUTEX_INITIALIZER, .requested = PTHREAD_COND_INITIALIZER};

#define FRAME_SECONDS (1.0 / 60)
#define LEAVE_SECONDS 0.375
#define LOADER_LIMIT 60 /* seconds; whatever is there by then is shown */

typedef int set_crtc(int, uint32_t, uint32_t, uint32_t, uint32_t, uint32_t *, int,
                     struct drm_mode_modeinfo *);

static struct handover *handover;
static struct {
    bool showing;
    struct animation animation;
    struct framebuffer picture;
    double drawn; /* when the desktop last changed */
    /* What Xorg wants on the panel, and the pixels of that picture. */
    set_crtc *set;
    int fd, width, height, stride, connector_count;
    uint32_t crtc, framebuffer, handle, x, y, connectors[4];
    struct drm_mode_modeinfo mode;
    const uint32_t *desktop;
} loader;

/* The startup program has the display until asked. This runs before Xorg opens it. */
__attribute__((constructor)) static void take_display(void) {
    int fd = open(HANDOVER, O_RDWR | O_CLOEXEC);
    if (fd < 0) {
        return;
    }
    void *shared = mmap(NULL, sizeof(*handover), PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
    close(fd);
    if (shared == MAP_FAILED) {
        return;
    }
    handover = shared;
    handover->wanted = 1;
    for (int wait = 0; !handover->given && wait < 200; wait++) {
        usleep(5000);
    }
}

/* Home ends in a row of buttons, so it is complete once they are there. */
static bool home_is_up(void) {
    for (int above = 60; above <= 100; above += 8) {
        const uint32_t *row = loader.desktop + (size_t)(loader.height - above) * loader.stride;
        for (int x = 1; x < loader.width; x++) {
            if ((row[x] ^ row[0]) & 0xffffff) {
                return now() - loader.drawn > 0.25;
            }
        }
    }
    return false;
}

static void *play_loader(void *unused) {
    (void)unused;
    double length = animation_length(), seconds = handover->seconds;
    double started = now(), previous = started, speed = 1, end = 0;
    bool leaving = false, fading = false;
    for (;;) {
        double time = now();
        seconds += (time - previous) * speed;
        previous = time;
        if (!leaving && (home_is_up() || time - started > LOADER_LIMIT)) {
            leaving = true;
            fading = seconds >= length;
            end = fading ? seconds + LEAVE_SECONDS : length;
            /* The word is always spelled once, but Home should not wait long. */
            speed = fading ? 1 : fmax(1, length - seconds);
        }
        if (leaving && seconds >= end) {
            break;
        }
        struct area changed;
        double fade = fading ? 1 - (end - seconds) / LEAVE_SECONDS : 0;
        if (animation_draw(&loader.animation, seconds, fade, &changed)) {
            framebuffer_send(loader.fd, loader.picture.id, changed);
        }
        double rest = FRAME_SECONDS - (now() - time);
        if (rest > 0) {
            usleep((useconds_t)(rest * 1e6));
        }
    }
    pthread_mutex_lock(&update.lock);
    loader.set(loader.fd, loader.crtc, loader.framebuffer, loader.x, loader.y,
               loader.connectors, loader.connector_count, &loader.mode);
    loader.showing = false;
    pthread_mutex_unlock(&update.lock);
    munmap((void *)loader.desktop, (size_t)loader.stride * loader.height * 4);
    animation_end(&loader.animation);
    framebuffer_free(loader.fd, &loader.picture);
    return NULL;
}

static bool prepare_loader(void) {
    struct area changed;
    if (loader.handle == 0 || loader.mode.hdisplay != loader.width
        || loader.mode.vdisplay != loader.height
        || !framebuffer_create(loader.fd, loader.width, loader.height, &loader.picture)) {
        return false;
    }
    loader.desktop = framebuffer_map(loader.fd, loader.handle,
                                     (size_t)loader.stride * loader.height * 4);
    if (loader.desktop == NULL
        || !animation_start(&loader.animation, loader.picture.pixels,
                            loader.picture.stride, loader.width, loader.height)) {
        framebuffer_free(loader.fd, &loader.picture);
        return false;
    }
    animation_draw(&loader.animation, handover->seconds, 0, &changed);
    loader.drawn = now();
    return true;
}

int drmModeAddFB(int fd, uint32_t width, uint32_t height, uint8_t depth, uint8_t bits,
                 uint32_t pitch, uint32_t handle, uint32_t *framebuffer) {
    static int (*add)(int, uint32_t, uint32_t, uint8_t, uint8_t, uint32_t, uint32_t,
                      uint32_t *);
    if (add == NULL) {
        add = dlsym(RTLD_NEXT, "drmModeAddFB");
    }
    int result = add == NULL ? -1
                             : add(fd, width, height, depth, bits, pitch, handle, framebuffer);
    if (result == 0 && !loader.showing) {
        loader.framebuffer = *framebuffer;
        loader.handle = handle;
        loader.width = (int)width;
        loader.height = (int)height;
        loader.stride = (int)pitch / 4;
    }
    return result;
}

int drmModeSetCrtc(int fd, uint32_t crtc, uint32_t framebuffer, uint32_t x, uint32_t y,
                   uint32_t *connectors, int count, struct drm_mode_modeinfo *mode) {
    if (loader.set == NULL) {
        loader.set = dlsym(RTLD_NEXT, "drmModeSetCrtc");
    }
    if (loader.set == NULL) {
        return -1;
    }
    if (handover == NULL || handover->taken || framebuffer != loader.framebuffer
        || mode == NULL || count > (int)(sizeof(loader.connectors) / sizeof(loader.connectors[0]))) {
        pthread_mutex_lock(&update.lock);
        /* While the animation plays, only remember what Xorg wants. */
        bool hidden = loader.showing && crtc == loader.crtc && mode != NULL;
        int result = hidden ? 0 : loader.set(fd, crtc, framebuffer, x, y, connectors, count, mode);
        pthread_mutex_unlock(&update.lock);
        return result;
    }
    loader.fd = fd;
    loader.crtc = crtc;
    loader.x = x;
    loader.y = y;
    loader.connector_count = count;
    memcpy(loader.connectors, connectors, count * sizeof(connectors[0]));
    loader.mode = *mode;
    int result = -1;
    if (prepare_loader()) {
        result = loader.set(fd, crtc, loader.picture.id, 0, 0, connectors, count, mode);
        loader.showing = result == 0;
        if (loader.showing && !start_thread(play_loader)) {
            loader.showing = false;
        }
    }
    if (!loader.showing) {
        result = loader.set(fd, crtc, framebuffer, x, y, connectors, count, mode);
    }
    handover->taken = 1;
    return result;
}

static void *send_updates(void *unused) {
    (void)unused;
    for (;;) {
        pthread_mutex_lock(&update.lock);
        while (!update.pending) {
            pthread_cond_wait(&update.requested, &update.lock);
        }
        int fd = update.fd;
        uint32_t framebuffer = update.framebuffer;
        struct clip area = update.area;
        update.pending = false;
        pthread_mutex_unlock(&update.lock);
        update.send(fd, framebuffer, &area, 1);
    }
    return NULL;
}

int drmModeDirtyFB(int fd, uint32_t framebuffer, struct clip *areas, uint32_t count) {
    static bool started;
    pthread_mutex_lock(&update.lock);
    bool hidden = loader.showing;
    if (hidden) {
        loader.drawn = now();
    }
    pthread_mutex_unlock(&update.lock);
    if (hidden) {
        return 0;
    }
    if (!started) {
        update.send = dlsym(RTLD_NEXT, "drmModeDirtyFB");
        if (update.send == NULL) {
            return -1;
        }
        /* Xorg stops asking for updates if the driver does not need them. */
        int result = update.send(fd, framebuffer, areas, count);
        started = result == 0 && start_thread(send_updates);
        return result;
    }
    pthread_mutex_lock(&update.lock);
    for (uint32_t index = 0; index < count; index++) {
        if (!update.pending && index == 0) {
            update.area = areas[0];
            continue;
        }
        struct clip *merged = &update.area;
        merged->x1 = areas[index].x1 < merged->x1 ? areas[index].x1 : merged->x1;
        merged->y1 = areas[index].y1 < merged->y1 ? areas[index].y1 : merged->y1;
        merged->x2 = areas[index].x2 > merged->x2 ? areas[index].x2 : merged->x2;
        merged->y2 = areas[index].y2 > merged->y2 ? areas[index].y2 : merged->y2;
    }
    update.fd = fd;
    update.framebuffer = framebuffer;
    update.pending = true;
    pthread_cond_signal(&update.requested);
    pthread_mutex_unlock(&update.lock);
    return 0;
}
