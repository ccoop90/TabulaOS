/*
 * Lights the OnePlus 12 panel and plays the boot animation until Xorg takes over.
 *
 * It refuses to program any panel that does not offer the expected resolution,
 * so a wrongly selected panel driver never sends its commands to the hardware.
 *
 * The program exits once the panel is lit, but leaves a child playing. If
 * nothing held the display, the driver would switch the panel off until Xorg
 * starts, and the touch controller goes to sleep with the panel.
 */
#define _GNU_SOURCE
#include "boot-animation.h"

#include <drm/drm.h>
#include <drm/drm_mode.h>
#include <errno.h>
#include <fcntl.h>
#include <math.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/ioctl.h>
#include <sys/mman.h>
#include <time.h>
#include <unistd.h>

#define PANEL_WIDTH 1440
#define PANEL_HEIGHT 3168
#define PANEL_REFRESH 60
#define PANEL_CONNECTOR DRM_MODE_CONNECTOR_DSI
#define BACKLIGHT "/sys/class/backlight/panel0-backlight"
#define MAX_ITEMS 64

enum { EXIT_NO_DEVICE = 2, EXIT_WRONG_PANEL = 3, EXIT_MODESET = 4 };

struct output {
    uint32_t connector;
    uint32_t crtc;
    struct framebuffer picture;
    struct drm_mode_modeinfo mode;
};

static int drm_call(int fd, unsigned long request, void *argument) {
    int result;
    do {
        result = ioctl(fd, request, argument);
    } while (result != 0 && (errno == EINTR || errno == EAGAIN));
    return result;
}

static double now(void) {
    struct timespec time;
    clock_gettime(CLOCK_MONOTONIC, &time);
    return time.tv_sec + time.tv_nsec / 1e9;
}

static int read_number(const char *path) {
    char text[32] = "";
    int fd = open(path, O_RDONLY | O_CLOEXEC);
    if (fd < 0) {
        return -1;
    }
    ssize_t length = read(fd, text, sizeof(text) - 1);
    close(fd);
    return length > 0 ? atoi(text) : -1;
}

static void set_brightness(int percent) {
    int maximum = read_number(BACKLIGHT "/max_brightness");
    int fd = open(BACKLIGHT "/brightness", O_WRONLY | O_CLOEXEC);
    if (maximum <= 0 || fd < 0
        || dprintf(fd, "%d\n", maximum * percent / 100) < 0) {
        printf("brightness: could not be set\n");
    }
    if (fd >= 0) {
        close(fd);
    }
}

static int find_output(int fd, struct output *output) {
    uint32_t connectors[MAX_ITEMS], crtcs[MAX_ITEMS], encoders[MAX_ITEMS];
    struct drm_mode_card_res resources = {
        .connector_id_ptr = (uintptr_t)connectors,
        .crtc_id_ptr = (uintptr_t)crtcs,
        .encoder_id_ptr = (uintptr_t)encoders,
        .count_connectors = MAX_ITEMS,
        .count_crtcs = MAX_ITEMS,
        .count_encoders = MAX_ITEMS,
    };
    if (drm_call(fd, DRM_IOCTL_MODE_GETRESOURCES, &resources) != 0) {
        printf("resources: %s\n", strerror(errno));
        return EXIT_NO_DEVICE;
    }
    for (uint32_t index = 0; index < resources.count_connectors; index++) {
        static struct drm_mode_modeinfo modes[256];
        uint32_t linked[MAX_ITEMS];
        struct drm_mode_get_connector connector = {
            .connector_id = connectors[index],
            .modes_ptr = (uintptr_t)modes,
            .encoders_ptr = (uintptr_t)linked,
            .count_modes = sizeof(modes) / sizeof(modes[0]),
            .count_encoders = MAX_ITEMS,
        };
        /* The driver only looks for a panel when asked for no modes. */
        struct drm_mode_get_connector probe = {.connector_id = connectors[index]};
        drm_call(fd, DRM_IOCTL_MODE_GETCONNECTOR, &probe);
        if (drm_call(fd, DRM_IOCTL_MODE_GETCONNECTOR, &connector) != 0
            || connector.connector_type != PANEL_CONNECTOR
            || connector.connector_type_id != 1 || connector.connection != 1) {
            continue;
        }
        const struct drm_mode_modeinfo *chosen = NULL;
        for (uint32_t item = 0; item < connector.count_modes && chosen == NULL; item++) {
            if (modes[item].hdisplay == PANEL_WIDTH
                && modes[item].vdisplay == PANEL_HEIGHT
                && modes[item].vrefresh == PANEL_REFRESH) {
                chosen = &modes[item];
            }
        }
        if (chosen == NULL) {
            printf("the panel is not %dx%d; leaving it untouched\n", PANEL_WIDTH,
                   PANEL_HEIGHT);
            return EXIT_WRONG_PANEL;
        }
        for (uint32_t item = 0; item < connector.count_encoders; item++) {
            struct drm_mode_get_encoder encoder = {.encoder_id = linked[item]};
            if (drm_call(fd, DRM_IOCTL_MODE_GETENCODER, &encoder) != 0) {
                continue;
            }
            for (uint32_t bit = 0; bit < resources.count_crtcs; bit++) {
                if (encoder.possible_crtcs & (1U << bit)) {
                    output->connector = connector.connector_id;
                    output->crtc = crtcs[bit];
                    output->mode = *chosen;
                    printf("connector %u, crtc %u, mode %s\n", output->connector,
                           output->crtc, output->mode.name);
                    return 0;
                }
            }
        }
        return EXIT_MODESET;
    }
    printf("the panel is not connected\n");
    return EXIT_WRONG_PANEL;
}

static int light_panel(int fd, const struct output *output) {
    uint32_t connector = output->connector;
    struct drm_mode_crtc crtc = {
        .crtc_id = output->crtc, .fb_id = output->picture.id, .mode = output->mode,
        .mode_valid = 1, .set_connectors_ptr = (uintptr_t)&connector, .count_connectors = 1};
    double started = now();
    int result = display_show(fd, &crtc);
    printf("panel on: %s, %.0f ms, %d pipes\n", result == 0 ? "ok" : strerror(errno),
           (now() - started) * 1000, display_pipes());
    return result;
}

static void darken_panel(int fd, const struct output *output) {
    struct drm_mode_crtc crtc = {.crtc_id = output->crtc};
    int result = drm_call(fd, DRM_IOCTL_MODE_SETCRTC, &crtc);
    printf("panel off: %s\n", result == 0 ? "ok" : strerror(errno));
}

static void measure_updates(int fd, const struct output *output, int count) {
    struct area all = {0, 0, output->mode.hdisplay, output->mode.vdisplay};
    int failures = 0;
    double started = now();
    for (int index = 0; index < count; index++) {
        failures += framebuffer_send(fd, output->picture.id, all) != 0;
    }
    printf("%d updates: %.0f ms each, %d failed\n", count,
           (now() - started) * 1000 / count, failures);
}

/* Shared with Xorg, which starts long after this program has left its root. */
static struct handover *create_handover(void) {
    int fd = open(HANDOVER, O_RDWR | O_CREAT | O_TRUNC | O_CLOEXEC, 0600);
    struct handover *handover = MAP_FAILED;
    if (fd >= 0 && ftruncate(fd, sizeof(*handover)) == 0) {
        handover = mmap(NULL, sizeof(*handover), PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
    }
    if (fd >= 0) {
        close(fd);
    }
    return handover == MAP_FAILED ? NULL : handover;
}

static void play(int fd, const struct output *output, struct animation *animation,
                 struct handover *handover) {
    double started = now();
    while (!handover->wanted) {
        struct area changed;
        double seconds = now() - started;
        double rest = 0;
        if (animation_draw(animation, seconds, 0, &changed)) {
            framebuffer_send(fd, output->picture.id, changed);
            rest = TRANSFER_SECONDS;
        }
        handover->seconds = seconds;
        rest = fmax(rest, seconds + 1.0 / PANEL_REFRESH - (now() - started));
        if (rest > 0) {
            usleep((useconds_t)(rest * 1e6));
        }
    }
    drm_call(fd, DRM_IOCTL_DROP_MASTER, NULL);
    handover->given = 1;
    /* The panel would go dark if this picture disappeared before Xorg's is up. */
    while (!handover->taken) {
        usleep(20000);
    }
}

int main(int argc, char **argv) {
    int percent = argc > 1 ? atoi(argv[1]) : 35;
    struct output output;
    struct animation animation;
    setvbuf(stdout, NULL, _IOLBF, 0);

    int fd = open("/dev/dri/card0", O_RDWR | O_CLOEXEC);
    if (fd < 0) {
        printf("open card0: %s\n", strerror(errno));
        return EXIT_NO_DEVICE;
    }
    int result = find_output(fd, &output);
    if (result != 0) {
        return result;
    }
    int width = output.mode.hdisplay, height = output.mode.vdisplay;
    if (drm_call(fd, DRM_IOCTL_SET_MASTER, NULL) != 0
        || !framebuffer_create(fd, width, height, &output.picture)) {
        printf("prepare display: %s\n", strerror(errno));
        return EXIT_MODESET;
    }
    /*
     * In the state the bootloader leaves the panel, each update takes 100 ms.
     * Switching it off and on once gives it the driver's own state.
     */
    if (light_panel(fd, &output) != 0) {
        return EXIT_MODESET;
    }
    set_brightness(percent);
    measure_updates(fd, &output, 2);
    darken_panel(fd, &output);
    usleep(200000);
    bool ready = animation_start(&animation, output.picture.pixels,
                                 output.picture.stride, width, height);
    if (light_panel(fd, &output) != 0) {
        return EXIT_MODESET;
    }
    set_brightness(percent);
    measure_updates(fd, &output, 5);

    struct handover *handover = ready ? create_handover() : NULL;
    if (handover == NULL) {
        printf("animation: could not be started\n");
    }
    pid_t player = fork();
    if (player == 0) {
        if (handover != NULL) {
            play(fd, &output, &animation, handover);
            _exit(0);
        }
        drm_call(fd, DRM_IOCTL_DROP_MASTER, NULL);
        for (;;) {
            pause();
        }
    }
    printf("splash shown by process %d\n", player);
    return player > 0 ? 0 : EXIT_MODESET;
}
