/*
 * The touchscreen's part of what xorg-oneplus12.so changes in Xorg.
 *
 * A touchscreen, not a touchpad: the panel reports BTN_TOOL_FINGER, which makes
 * the evdev driver treat it as a laptop touchpad. The kernel marks it as a direct
 * device, so hide that one key and let the driver configure a touchscreen.
 *
 * Holding the phone: the screen bends around its long sides, so the hand that
 * holds it often rests on the glass. Programs without touch support of their own,
 * the shell among them, only get the first finger, and Xorg keeps every other one
 * from them until that one leaves: with a thumb on the edge no button works. So
 * a finger that lands on the outermost strip is kept back until it shows what it
 * is. One that moves is a swipe and is passed on from where it began. One that
 * soon leaves is a tap. One that stays is the hand, and Xorg never hears of it.
 */
#include <dlfcn.h>
#include <errno.h>
#include <linux/input.h>
#include <stdbool.h>
#include <stddef.h>

#define STRIP 0.04 /* of the width on each side: 2.7 mm */
#define SWIPE 0.017 /* of the width: 1.2 mm, what the shell takes for a swipe */
#define REST 0.5 /* seconds after which a finger that has not moved is the hand */

/* Of libevdev, whose interface is stable. */
enum { READ_SYNC = 1, READ_FORCE_SYNC = 4 };
enum { STATUS_SUCCESS = 0, STATUS_SYNC = 1 };

static struct {
    int (*has_property)(const void *, unsigned int);
    int (*has_event_code)(const void *, unsigned int, unsigned int);
    int (*next_event)(void *, unsigned int, struct input_event *);
    int (*get_num_slots)(const void *);
    int (*get_current_slot)(const void *);
    int (*get_slot_value)(const void *, unsigned int, unsigned int);
    int (*get_abs_maximum)(const void *, unsigned int);
} evdev;

static bool find_evdev(void) {
    static bool tried, found;
    if (tried) {
        return found;
    }
    tried = true;
    void *library = dlopen("libevdev.so.2", RTLD_LAZY);
    if (library == NULL) {
        return false;
    }
    evdev.has_property = dlsym(library, "libevdev_has_property");
    evdev.has_event_code = dlsym(library, "libevdev_has_event_code");
    evdev.next_event = dlsym(library, "libevdev_next_event");
    evdev.get_num_slots = dlsym(library, "libevdev_get_num_slots");
    evdev.get_current_slot = dlsym(library, "libevdev_get_current_slot");
    evdev.get_slot_value = dlsym(library, "libevdev_get_slot_value");
    evdev.get_abs_maximum = dlsym(library, "libevdev_get_abs_maximum");
    found = evdev.has_property != NULL && evdev.has_event_code != NULL
        && evdev.next_event != NULL && evdev.get_num_slots != NULL
        && evdev.get_current_slot != NULL && evdev.get_slot_value != NULL
        && evdev.get_abs_maximum != NULL;
    return found;
}

int libevdev_has_event_code(const void *device, unsigned int type, unsigned int code) {
    if (!find_evdev()) {
        return 0;
    }
    if (type == EV_KEY && code == BTN_TOOL_FINGER
        && evdev.has_property(device, INPUT_PROP_DIRECT)) {
        return 0;
    }
    return evdev.has_event_code(device, type, code);
}

#define FINGERS 16
#define QUEUE 512 /* events; one report of the panel becomes far fewer */

struct finger {
    enum { AWAY, KEPT_BACK, PASSED_ON } state;
    int id, x, y, first_x, first_y;
    double since;
    bool moved;
};

/* There is one touchscreen, and only Xorg's input thread reads it. */
static struct {
    const void *device;
    int slots, slot, width, passed_on;
    struct finger finger[FINGERS];
    struct input_event queue[QUEUE];
    int first, count;
} touch;

static double seconds(const struct input_event *event) {
    return event->input_event_sec + event->input_event_usec / 1e6;
}

static void put(const struct input_event *at, int type, int code, int value) {
    if (touch.count < QUEUE) {
        struct input_event *event = &touch.queue[touch.count++];
        *event = *at;
        event->type = type;
        event->code = code;
        event->value = value;
    }
}

static void put_place(const struct input_event *at, int x, int y) {
    put(at, EV_ABS, ABS_MT_POSITION_X, x);
    put(at, EV_ABS, ABS_MT_POSITION_Y, y);
}

static void put_buttons(const struct input_event *at, int down) {
    put(at, EV_KEY, BTN_TOUCH, down);
    put(at, EV_KEY, BTN_TOOL_FINGER, down);
}

static void put_move(const struct input_event *at, int slot) {
    put(at, EV_ABS, ABS_MT_SLOT, slot);
    put_place(at, touch.finger[slot].x, touch.finger[slot].y);
    put(at, EV_SYN, SYN_REPORT, 0);
    touch.finger[slot].moved = false;
}

/*
 * Lets Xorg see a finger land where it did. The driver passes a finger on as soon as
 * a slot is named again, so that is done once: otherwise it lands where the last one was.
 */
static void pass_on(const struct input_event *at, int slot) {
    struct finger *finger = &touch.finger[slot];
    put(at, EV_ABS, ABS_MT_SLOT, slot);
    put(at, EV_ABS, ABS_MT_TRACKING_ID, finger->id);
    if (touch.passed_on++ == 0) {
        put_buttons(at, 1);
    }
    put_place(at, finger->first_x, finger->first_y);
    put(at, EV_SYN, SYN_REPORT, 0);
    finger->state = PASSED_ON;
    finger->moved = finger->x != finger->first_x || finger->y != finger->first_y;
}

static void lift(const struct input_event *at, int slot) {
    struct finger *finger = &touch.finger[slot];
    if (finger->state == KEPT_BACK && seconds(at) - finger->since < REST) {
        pass_on(at, slot);
    }
    if (finger->state == PASSED_ON) {
        if (finger->moved) {
            put_move(at, slot);
        }
        put(at, EV_ABS, ABS_MT_SLOT, slot);
        put(at, EV_ABS, ABS_MT_TRACKING_ID, -1);
        if (--touch.passed_on == 0) {
            put_buttons(at, 0);
        }
        put(at, EV_SYN, SYN_REPORT, 0);
    }
    finger->state = AWAY;
    finger->moved = false;
}

/* The panel's report is complete: decides about each finger. */
static void finish_report(const struct input_event *at) {
    for (int slot = 0; slot < touch.slots; slot++) {
        struct finger *finger = &touch.finger[slot];
        if (finger->state == KEPT_BACK) {
            if (finger->since == 0) { /* it has just landed, and now its place is known */
                finger->since = seconds(at);
                finger->first_x = finger->x;
                finger->first_y = finger->y;
                if (finger->x >= STRIP * touch.width && finger->x <= (1 - STRIP) * touch.width) {
                    pass_on(at, slot);
                }
            }
            double x = finger->x - finger->first_x, y = finger->y - finger->first_y;
            double far = SWIPE * touch.width;
            if (finger->state == KEPT_BACK && seconds(at) - finger->since < REST
                && x * x + y * y >= far * far) {
                pass_on(at, slot);
            }
        }
        if (finger->state == PASSED_ON && finger->moved) {
            put_move(at, slot);
        }
    }
}

static void take(const struct input_event *event) {
    struct finger *finger = &touch.finger[touch.slot];
    if (event->type == EV_SYN && event->code == SYN_REPORT) {
        finish_report(event);
    } else if (event->type == EV_ABS && event->code == ABS_MT_SLOT) {
        touch.slot = event->value >= 0 && event->value < touch.slots ? event->value : 0;
    } else if (event->type == EV_ABS && event->code == ABS_MT_TRACKING_ID) {
        if (finger->state != AWAY) {
            lift(event, touch.slot);
        }
        if (event->value >= 0) {
            finger->state = KEPT_BACK;
            finger->id = event->value;
            finger->since = 0;
        }
    } else if (event->type == EV_ABS && event->code == ABS_MT_POSITION_X) {
        finger->x = event->value;
        finger->moved = true;
    } else if (event->type == EV_ABS && event->code == ABS_MT_POSITION_Y) {
        finger->y = event->value;
        finger->moved = true;
    } else if (event->type == EV_KEY && event->code != BTN_TOUCH
               && event->code != BTN_TOOL_FINGER) {
        put(event, event->type, event->code, event->value);
        put(event, EV_SYN, SYN_REPORT, 0);
    }
    /* The rest repeats for a single finger, or for a size that nothing uses. */
}

/* The kernel only tells what changes, so what holds already has to be asked for. */
static void start_over(void) {
    touch.first = touch.count = touch.passed_on = 0;
    touch.width = evdev.get_abs_maximum(touch.device, ABS_MT_POSITION_X);
    touch.slot = evdev.get_current_slot(touch.device);
    if (touch.slot < 0 || touch.slot >= touch.slots) {
        touch.slot = 0;
    }
    for (int slot = 0; slot < touch.slots; slot++) {
        touch.finger[slot] = (struct finger){
            .x = evdev.get_slot_value(touch.device, slot, ABS_MT_POSITION_X),
            .y = evdev.get_slot_value(touch.device, slot, ABS_MT_POSITION_Y)};
    }
}

static bool is_touchscreen(const void *device) {
    if (device == touch.device) {
        return true;
    }
    int slots = evdev.has_property(device, INPUT_PROP_DIRECT) ? evdev.get_num_slots(device) : 0;
    if (slots < 1 || slots > FINGERS) {
        return false;
    }
    touch.device = device;
    touch.slots = slots;
    start_over();
    return true;
}

int libevdev_next_event(void *device, unsigned int flags, struct input_event *event) {
    if (!find_evdev()) {
        return -ENOSYS;
    }
    if (!is_touchscreen(device)) {
        return evdev.next_event(device, flags, event);
    }
    if (flags & READ_FORCE_SYNC) { /* the driver opens the touchscreen */
        int status = evdev.next_event(device, flags, event);
        start_over();
        return status;
    }
    /* What a report becomes is handed out before the next one is read. */
    while (touch.first == touch.count) {
        struct input_event next;
        touch.first = touch.count = 0;
        int status = evdev.next_event(device, flags, &next);
        if (status < 0 || (status == STATUS_SYNC && !(flags & READ_SYNC))) {
            if (status >= 0) {
                *event = next;
            }
            return status; /* nothing more, or some were lost and the driver asks what holds */
        }
        take(&next);
    }
    *event = touch.queue[touch.first++];
    return flags & READ_SYNC ? STATUS_SYNC : STATUS_SUCCESS;
}
