#include "display.h"

#include <errno.h>
#include <string.h>
#include <sys/ioctl.h>
#include <sys/mman.h>

#define PRIMARY 1 /* the kernel's name for the layer every screen has */
#define CURSOR 2
#define XRGB8888 0x34325258
#define MAX_ITEMS 64
#define MAX_PROPERTIES 256
#define MAX_FORMATS 256
#define MAX_CONNECTORS 4

enum {
    FB_ID, CRTC_ID, CRTC_X, CRTC_Y, CRTC_W, CRTC_H, SRC_X, SRC_Y, SRC_W, SRC_H, TYPE,
    PROPERTIES,
};
#define PLACEMENT TYPE /* everything before it says what is shown where */

static const char *const property_name[PROPERTIES] = {
    "FB_ID", "CRTC_ID", "CRTC_X", "CRTC_Y", "CRTC_W", "CRTC_H",
    "SRC_X", "SRC_Y", "SRC_W", "SRC_H", "type",
};

struct pipe {
    uint32_t plane;
    uint32_t property[PROPERTIES];
};

static struct {
    struct drm_mode_crtc request;
    uint32_t connectors[MAX_CONNECTORS];
    int count;
    struct pipe pipe[2];
} shown;

static int request(int display, unsigned long kind, void *details) {
    int result;
    do {
        result = ioctl(display, kind, details);
    } while (result != 0 && (errno == EINTR || errno == EAGAIN));
    return result;
}

uint32_t *framebuffer_map(int display, uint32_t handle, size_t size) {
    struct drm_mode_map_dumb map = {.handle = handle};
    if (request(display, DRM_IOCTL_MODE_MAP_DUMB, &map) != 0) {
        return NULL;
    }
    void *pixels = mmap(NULL, size, PROT_READ | PROT_WRITE, MAP_SHARED, display,
                        (off_t)map.offset);
    return pixels == MAP_FAILED ? NULL : pixels;
}

bool framebuffer_create(int display, int width, int height,
                        struct framebuffer *framebuffer) {
    struct drm_mode_create_dumb create = {.width = width, .height = height, .bpp = 32};
    *framebuffer = (struct framebuffer){0};
    if (request(display, DRM_IOCTL_MODE_CREATE_DUMB, &create) != 0) {
        return false;
    }
    framebuffer->handle = create.handle;
    framebuffer->stride = create.pitch / sizeof(uint32_t);
    framebuffer->size = create.size;
    struct drm_mode_fb_cmd add = {.width = width, .height = height,
                                  .pitch = create.pitch, .bpp = 32, .depth = 24,
                                  .handle = create.handle};
    framebuffer->pixels = framebuffer_map(display, create.handle, create.size);
    if (framebuffer->pixels == NULL
        || request(display, DRM_IOCTL_MODE_ADDFB, &add) != 0) {
        framebuffer_free(display, framebuffer);
        return false;
    }
    framebuffer->id = add.fb_id;
    return true;
}

void framebuffer_free(int display, struct framebuffer *framebuffer) {
    struct drm_mode_destroy_dumb destroy = {.handle = framebuffer->handle};
    if (framebuffer->id != 0) {
        request(display, DRM_IOCTL_MODE_RMFB, &framebuffer->id);
    }
    if (framebuffer->pixels != NULL) {
        munmap(framebuffer->pixels, framebuffer->size);
    }
    if (framebuffer->handle != 0) {
        request(display, DRM_IOCTL_MODE_DESTROY_DUMB, &destroy);
    }
    *framebuffer = (struct framebuffer){0};
}

int framebuffer_send(int display, uint32_t id, struct area area) {
    struct drm_clip_rect clip = {area.left, area.top, area.right, area.bottom};
    struct drm_mode_fb_dirty_cmd dirty = {
        .fb_id = id, .num_clips = 1, .clips_ptr = (uintptr_t)&clip};
    return request(display, DRM_IOCTL_MODE_DIRTYFB, &dirty);
}

/* Looks up a pipe's settings by name. Returns its type, or -1 if some are missing. */
static int read_pipe(int display, uint32_t plane, struct pipe *pipe) {
    uint32_t ids[MAX_PROPERTIES];
    uint64_t values[MAX_PROPERTIES];
    struct drm_mode_obj_get_properties list = {
        .props_ptr = (uintptr_t)ids, .prop_values_ptr = (uintptr_t)values,
        .count_props = MAX_PROPERTIES, .obj_id = plane,
        .obj_type = DRM_MODE_OBJECT_PLANE};
    if (request(display, DRM_IOCTL_MODE_OBJ_GETPROPERTIES, &list) != 0
        || list.count_props > MAX_PROPERTIES) {
        return -1;
    }
    int type = -1, found = 0;
    pipe->plane = plane;
    for (uint32_t index = 0; index < list.count_props; index++) {
        struct drm_mode_get_property property = {.prop_id = ids[index]};
        if (request(display, DRM_IOCTL_MODE_GETPROPERTY, &property) != 0) {
            continue;
        }
        for (int name = 0; name < PROPERTIES; name++) {
            if (strncmp(property.name, property_name[name], sizeof(property.name)) == 0) {
                pipe->property[name] = ids[index];
                found++;
                type = name == TYPE ? (int)values[index] : type;
            }
        }
    }
    return found == PROPERTIES ? type : -1;
}

/* Lists the pipes, and which of the bits that stand for screens is this one's. */
static uint32_t list_pipes(int display, uint32_t crtc, uint32_t *planes, uint32_t *count) {
    uint32_t crtcs[MAX_ITEMS], screen = 0;
    struct drm_set_client_cap every_pipe = {DRM_CLIENT_CAP_UNIVERSAL_PLANES, 1};
    /*
     * Changing several pipes at once. The kernel turns programs whose name starts
     * with an X away unless they say 2, because of a fault Xorg's own code had.
     */
    struct drm_set_client_cap atomic = {DRM_CLIENT_CAP_ATOMIC, 2};
    struct drm_mode_card_res screens = {.crtc_id_ptr = (uintptr_t)crtcs,
                                        .count_crtcs = MAX_ITEMS};
    struct drm_mode_get_plane_res all = {.plane_id_ptr = (uintptr_t)planes,
                                         .count_planes = MAX_ITEMS};
    *count = 0;
    request(display, DRM_IOCTL_SET_CLIENT_CAP, &every_pipe);
    request(display, DRM_IOCTL_SET_CLIENT_CAP, &atomic);
    if (request(display, DRM_IOCTL_MODE_GETRESOURCES, &screens) != 0
        || request(display, DRM_IOCTL_MODE_GETPLANERESOURCES, &all) != 0
        || all.count_planes > MAX_ITEMS) {
        return 0;
    }
    for (uint32_t index = 0; index < screens.count_crtcs && index < 32; index++) {
        screen |= crtcs[index] == crtc ? 1U << index : 0;
    }
    *count = all.count_planes;
    return screen;
}

/*
 * Finds the pipe that shows a screen, and one that could take half of its width.
 * A second pipe that another program left on this screen will do as well.
 */
static void find_pipes(int display, uint32_t crtc) {
    uint32_t planes[MAX_ITEMS], count;
    uint32_t screen = list_pipes(display, crtc, planes, &count);
    shown.count = 0;
    int limit = TABULA_SPLIT_DISPLAY ? 2 : 1;
    for (uint32_t index = 0; index < count && shown.count < limit; index++) {
        uint32_t formats[MAX_FORMATS];
        struct drm_mode_get_plane plane = {.plane_id = planes[index],
                                           .format_type_ptr = (uintptr_t)formats,
                                           .count_format_types = MAX_FORMATS};
        if (request(display, DRM_IOCTL_MODE_GETPLANE, &plane) != 0
            || !(plane.possible_crtcs & screen)
            || (plane.crtc_id != crtc && (shown.count == 0 || plane.crtc_id != 0))) {
            continue;
        }
        bool usable = false;
        for (uint32_t item = 0; item < plane.count_format_types && item < MAX_FORMATS;
             item++) {
            usable |= formats[item] == XRGB8888;
        }
        int type = usable ? read_pipe(display, planes[index], &shown.pipe[shown.count]) : -1;
        if (type >= 0 && type != CURSOR && (shown.count > 0 || type == PRIMARY)) {
            shown.count++;
        }
    }
}

struct change {
    int pipes, count;
    uint32_t plane[2], counts[2], property[2 * PLACEMENT];
    uint64_t value[2 * PLACEMENT];
};

static void set(struct change *change, const struct pipe *pipe, int property,
                uint64_t value) {
    if (change->pipes == 0 || change->plane[change->pipes - 1] != pipe->plane) {
        change->plane[change->pipes++] = pipe->plane;
    }
    change->counts[change->pipes - 1]++;
    change->property[change->count] = pipe->property[property];
    change->value[change->count++] = value;
}

/* All of it takes effect at once. */
static int apply(int display, struct change *change) {
    struct drm_mode_atomic atomic = {
        .count_objs = change->pipes, .objs_ptr = (uintptr_t)change->plane,
        .count_props_ptr = (uintptr_t)change->counts,
        .props_ptr = (uintptr_t)change->property,
        .prop_values_ptr = (uintptr_t)change->value};
    return request(display, DRM_IOCTL_MODE_ATOMIC, &atomic);
}

static int place(int display, int pipes) {
    const struct drm_mode_crtc *wanted = &shown.request;
    struct change change = {0};
    uint64_t height = wanted->mode.vdisplay;
    for (int index = 0; index < pipes; index++) {
        const struct pipe *pipe = &shown.pipe[index];
        uint64_t left = wanted->mode.hdisplay * index / pipes;
        uint64_t width = wanted->mode.hdisplay * (index + 1) / pipes - left;
        set(&change, pipe, FB_ID, wanted->fb_id);
        set(&change, pipe, CRTC_ID, wanted->crtc_id);
        set(&change, pipe, CRTC_X, left);
        set(&change, pipe, CRTC_Y, 0);
        set(&change, pipe, CRTC_W, width);
        set(&change, pipe, CRTC_H, height);
        set(&change, pipe, SRC_X, (wanted->x + left) << 16);
        set(&change, pipe, SRC_Y, (uint64_t)wanted->y << 16);
        set(&change, pipe, SRC_W, width << 16);
        set(&change, pipe, SRC_H, height << 16);
    }
    int result = apply(display, &change);
    if (result == 0) {
        shown.count = pipes;
    }
    return result;
}

static bool same_mode(const struct drm_mode_modeinfo *one,
                      const struct drm_mode_modeinfo *other) {
    return one->clock == other->clock && one->flags == other->flags
        && memcmp(&one->hdisplay, &other->hdisplay,
                  offsetof(struct drm_mode_modeinfo, vrefresh)
                      - offsetof(struct drm_mode_modeinfo, hdisplay)) == 0;
}

/*
 * Takes other pipes off a screen, because the driver refuses to put the full
 * width on one of them next to another. Even one that is off keeps the rest.
 */
static void leave_one_pipe(int display, uint32_t crtc, bool lit) {
    uint32_t planes[MAX_ITEMS], count;
    list_pipes(display, crtc, planes, &count);
    for (uint32_t index = 0; index < count; index++) {
        struct drm_mode_get_plane plane = {.plane_id = planes[index]};
        struct drm_mode_set_plane off = {.plane_id = planes[index]};
        if (request(display, DRM_IOCTL_MODE_GETPLANE, &plane) != 0 || plane.crtc_id != crtc) {
            continue;
        }
        if (lit) {
            lit = false; /* this is its own, which it cannot do without */
        } else {
            request(display, DRM_IOCTL_MODE_SETPLANE, &off);
        }
    }
}

int display_show(int display, const struct drm_mode_crtc *wanted) {
    struct drm_mode_crtc now = {.crtc_id = wanted->crtc_id};
    if (wanted->count_connectors > MAX_CONNECTORS) {
        errno = EINVAL;
        return -1;
    }
    shown.request = *wanted;
    memcpy(shown.connectors, (const void *)(uintptr_t)wanted->set_connectors_ptr,
           wanted->count_connectors * sizeof(shown.connectors[0]));
    shown.request.set_connectors_ptr = (uintptr_t)shown.connectors;
    bool lit = request(display, DRM_IOCTL_MODE_GETCRTC, &now) == 0 && now.mode_valid;
    if (lit && same_mode(&now.mode, &wanted->mode)) {
        find_pipes(display, wanted->crtc_id);
        if ((shown.count == 2 && place(display, 2) == 0)
            || (shown.count > 0 && place(display, 1) == 0)) {
            return 0;
        }
    }
    leave_one_pipe(display, wanted->crtc_id, lit);
    struct drm_mode_crtc whole = shown.request;
    int result = request(display, DRM_IOCTL_MODE_SETCRTC, &whole);
    if (result == 0) {
        find_pipes(display, wanted->crtc_id);
        if (shown.count == 2 && place(display, 2) != 0) {
            shown.count = 1;
        }
    }
    return result;
}

int display_swap(int display, uint32_t id) {
    shown.request.fb_id = id;
    if (shown.count == 0) {
        struct drm_mode_crtc whole = shown.request;
        return request(display, DRM_IOCTL_MODE_SETCRTC, &whole);
    }
    struct change change = {0};
    for (int index = 0; index < shown.count; index++) {
        set(&change, &shown.pipe[index], FB_ID, id);
    }
    return apply(display, &change);
}

int display_pipes(void) {
    return shown.count;
}
