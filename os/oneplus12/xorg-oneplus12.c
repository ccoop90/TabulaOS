/*
 * Loaded into Xorg with LD_PRELOAD on the OnePlus 12.
 *
 * Display: Xorg 21.1's modesetting driver only sets up RandR atoms for range and enum
 * connector properties, but looks through every property on each write. The
 * bitmask properties msm_drm adds therefore crash it with a NULL dereference,
 * and it also writes initial values back to private properties such as
 * RETIRE_FENCE. Reporting only standard DRM properties avoids both.
 *
 * Updates: the panel keeps its own copy of the picture, so every change has to be
 * sent to it, and the kernel call that does so waits up to one refresh. Xorg
 * makes that call after each batch of drawing requests, which slows programs
 * that draw in small pieces to a crawl. It would also draw on the picture while
 * it is being sent, which tears whatever moves. So Xorg's picture is never shown.
 * After each batch, what changed is copied to one that is not in use, and a
 * separate thread sends the latest copy as often as the panel takes one.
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
#include <stdio.h>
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

#define PICTURES 3 /* one on the panel, one on its way and one to copy to */
#define BAND 32    /* rows whose changes are kept track of together */
#define MAX_BANDS 128
#define MAX_CONNECTORS 4

static struct {
    pthread_mutex_t lock;
    pthread_cond_t changed;
    int display;
    /* The picture Xorg draws on, and where it wants it. */
    uint32_t framebuffer, handle;
    int width, height, stride;
    const uint32_t *pixels;
    struct drm_mode_crtc request;
    uint32_t connectors[MAX_CONNECTORS];
    /* Copies of it, and the columns of each band that are out of date there. */
    struct framebuffer picture[PICTURES];
    struct span {
        int left, right;
    } stale[PICTURES][MAX_BANDS];
    int next, sending, shown;
    bool visible, waiting;
} desktop = {
    .lock = PTHREAD_MUTEX_INITIALIZER, .changed = PTHREAD_COND_INITIALIZER,
    .sending = -1, .shown = -1,
};

/* Held while something is being put on the panel; taken before the other lock. */
static pthread_mutex_t panel = PTHREAD_MUTEX_INITIALIZER;

static int other_picture(int one, int other) {
    int picture = 0;
    while (picture == one || picture == other) {
        picture++;
    }
    return picture;
}

static void mark_changed(int left, int top, int right, int bottom) {
    right = right < desktop.width ? right : desktop.width;
    bottom = bottom < desktop.height ? bottom : desktop.height;
    if (left >= right) {
        return;
    }
    for (int picture = 0; picture < PICTURES; picture++) {
        for (int band = top / BAND; band * BAND < bottom; band++) {
            struct span *span = &desktop.stale[picture][band];
            bool clean = span->right == 0;
            span->left = clean || left < span->left ? left : span->left;
            span->right = right > span->right ? right : span->right;
        }
    }
}

/* Brings the free copy up to date and has it sent. */
static void publish(void) {
    struct framebuffer *copy = &desktop.picture[desktop.next];
    for (int band = 0; band * BAND < desktop.height; band++) {
        struct span *span = &desktop.stale[desktop.next][band];
        if (span->right == 0) {
            continue;
        }
        for (int row = band * BAND; row < (band + 1) * BAND && row < desktop.height; row++) {
            memcpy(copy->pixels + (size_t)row * copy->stride + span->left,
                   desktop.pixels + (size_t)row * desktop.stride + span->left,
                   (size_t)(span->right - span->left) * sizeof(uint32_t));
        }
        *span = (struct span){0};
    }
    desktop.waiting = true;
    pthread_cond_signal(&desktop.changed);
}

static void *send_pictures(void *unused) {
    (void)unused;
    pthread_mutex_lock(&desktop.lock);
    for (;;) {
        while (!desktop.waiting) {
            pthread_cond_wait(&desktop.changed, &desktop.lock);
        }
        desktop.sending = desktop.next;
        desktop.next = other_picture(desktop.sending, desktop.shown);
        desktop.waiting = false;
        pthread_mutex_unlock(&desktop.lock);
        /* Once this returns, the panel no longer needs the one before. */
        pthread_mutex_lock(&panel);
        display_swap(desktop.display, desktop.picture[desktop.sending].id);
        pthread_mutex_lock(&desktop.lock);
        pthread_mutex_unlock(&panel);
        desktop.shown = desktop.sending;
        desktop.sending = -1;
    }
    return NULL;
}

#define FRAME_SECONDS (1.0 / 60)
#define LEAVE_SECONDS 0.375
#define LOADER_LIMIT 60 /* seconds; whatever is there by then is shown */

static struct handover *handover;
static struct {
    bool showing;
    struct animation animation;
    struct framebuffer picture;
    double drawn; /* when the desktop last changed */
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
        const uint32_t *row = desktop.pixels + (size_t)(desktop.height - above) * desktop.stride;
        for (int x = 1; x < desktop.width; x++) {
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
        double time = now(), rest = 0;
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
            framebuffer_send(desktop.display, loader.picture.id, changed);
            rest = TRANSFER_SECONDS;
        }
        rest = fmax(rest, FRAME_SECONDS - (now() - time));
        if (rest > 0) {
            usleep((useconds_t)(rest * 1e6));
        }
    }
    pthread_mutex_lock(&desktop.lock);
    loader.showing = false;
    mark_changed(0, 0, desktop.width, desktop.height);
    publish();
    while (desktop.shown < 0) {
        pthread_mutex_unlock(&desktop.lock);
        usleep(5000);
        pthread_mutex_lock(&desktop.lock);
    }
    pthread_mutex_unlock(&desktop.lock);
    animation_end(&loader.animation);
    framebuffer_free(desktop.display, &loader.picture);
    return NULL;
}

static bool show_loader(void) {
    struct area changed;
    if (!framebuffer_create(desktop.display, desktop.width, desktop.height, &loader.picture)) {
        return false;
    }
    if (animation_start(&loader.animation, loader.picture.pixels, loader.picture.stride,
                        desktop.width, desktop.height)) {
        animation_draw(&loader.animation, handover->seconds, 0, &changed);
        desktop.request.fb_id = loader.picture.id;
        loader.drawn = now();
        loader.showing = display_show(desktop.display, &desktop.request) == 0;
        if (loader.showing && start_thread(play_loader)) {
            return true;
        }
        loader.showing = false;
        animation_end(&loader.animation);
    }
    framebuffer_free(desktop.display, &loader.picture);
    return false;
}

static int show_desktop(void) {
    mark_changed(0, 0, desktop.width, desktop.height);
    publish();
    desktop.request.fb_id = desktop.picture[desktop.next].id;
    int result = display_show(desktop.display, &desktop.request);
    if (result == 0) {
        desktop.shown = desktop.next;
        desktop.next = other_picture(desktop.shown, desktop.sending);
        /* An older copy may still be on its way. Follow it with this one. */
        mark_changed(0, 0, desktop.width, desktop.height);
        publish();
    }
    return result;
}

/* Without copies, Xorg's own picture is shown and sent directly. */
static bool prepare_copies(int fd, const struct drm_mode_modeinfo *mode) {
    static bool started;
    if (desktop.pixels != NULL) {
        return true;
    }
    if (desktop.handle == 0 || mode->hdisplay != desktop.width
        || mode->vdisplay != desktop.height || desktop.height > BAND * MAX_BANDS) {
        return false;
    }
    int made = 0;
    while (made < PICTURES
           && framebuffer_create(fd, desktop.width, desktop.height, &desktop.picture[made])) {
        made++;
    }
    const uint32_t *pixels = made < PICTURES ? NULL
        : framebuffer_map(fd, desktop.handle, (size_t)desktop.stride * desktop.height * 4);
    started = started || (pixels != NULL && start_thread(send_pictures));
    if (pixels == NULL || !started) {
        while (made > 0) {
            framebuffer_free(fd, &desktop.picture[--made]);
        }
        return false;
    }
    desktop.display = fd;
    desktop.pixels = pixels;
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
    if (result == 0 && desktop.pixels == NULL) {
        desktop.framebuffer = *framebuffer;
        desktop.handle = handle;
        desktop.width = (int)width;
        desktop.height = (int)height;
        desktop.stride = (int)pitch / 4;
    }
    return result;
}

int drmModeSetCrtc(int fd, uint32_t crtc, uint32_t framebuffer, uint32_t x, uint32_t y,
                   uint32_t *connectors, int count, struct drm_mode_modeinfo *mode) {
    static int (*set)(int, uint32_t, uint32_t, uint32_t, uint32_t, uint32_t *, int,
                      struct drm_mode_modeinfo *);
    if (set == NULL) {
        set = dlsym(RTLD_NEXT, "drmModeSetCrtc");
    }
    pthread_mutex_lock(&panel);
    pthread_mutex_lock(&desktop.lock);
    bool ours = desktop.request.crtc_id == 0 || crtc == desktop.request.crtc_id;
    int result = -1;
    if (!ours || mode == NULL || count > MAX_CONNECTORS) {
        desktop.visible = desktop.visible && !ours;
        result = set == NULL ? -1 : set(fd, crtc, framebuffer, x, y, connectors, count, mode);
    } else {
        memcpy(desktop.connectors, connectors, (size_t)count * sizeof(connectors[0]));
        desktop.request = (struct drm_mode_crtc){
            .crtc_id = crtc, .fb_id = framebuffer, .x = x, .y = y, .mode = *mode,
            .mode_valid = 1, .set_connectors_ptr = (uintptr_t)desktop.connectors,
            .count_connectors = (uint32_t)count};
        desktop.visible = framebuffer == desktop.framebuffer && prepare_copies(fd, mode);
        bool first = handover != NULL && !handover->taken;
        if (!desktop.visible) {
            result = display_show(fd, &desktop.request);
        } else if (loader.showing || (first && show_loader())) {
            result = 0; /* the desktop follows when the animation ends */
        } else {
            result = show_desktop();
        }
        if (first) {
            fprintf(stderr, "panel: %s, %d pipes\n", result == 0 ? "ok" : "refused",
                    display_pipes());
            handover->taken = 1;
        }
    }
    pthread_mutex_unlock(&desktop.lock);
    pthread_mutex_unlock(&panel);
    return result;
}

int drmModeDirtyFB(int fd, uint32_t framebuffer, struct clip *areas, uint32_t count) {
    static int (*send)(int, uint32_t, struct clip *, uint32_t);
    pthread_mutex_lock(&desktop.lock);
    bool copied = desktop.pixels != NULL && framebuffer == desktop.framebuffer;
    if (copied) {
        for (uint32_t index = 0; index < count; index++) {
            mark_changed(areas[index].x1, areas[index].y1, areas[index].x2, areas[index].y2);
        }
        if (loader.showing) {
            loader.drawn = now();
        } else if (desktop.visible) {
            publish();
        }
    }
    pthread_mutex_unlock(&desktop.lock);
    if (copied) {
        return 0;
    }
    if (send == NULL) {
        send = dlsym(RTLD_NEXT, "drmModeDirtyFB");
    }
    return send == NULL ? -1 : send(fd, framebuffer, areas, count);
}
