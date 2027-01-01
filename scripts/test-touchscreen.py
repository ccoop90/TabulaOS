"""Tests what os/oneplus12/touch-oneplus12.c makes of the panel's reports, with a stand-in for libevdev."""
from pathlib import Path
import subprocess
import tempfile
import unittest

SOURCE = Path(__file__).resolve().parents[1] / "os/oneplus12/touch-oneplus12.c"
WIDTH, HEIGHT = 1000, 2000
LIBEVDEV = r"""
#include <errno.h>
#include <linux/input.h>
#include <stdio.h>
static int lost;
int libevdev_has_property(const void *d, unsigned p) { return *(const char *)d == 't' && p == INPUT_PROP_DIRECT; }
int libevdev_has_event_code(const void *d, unsigned t, unsigned c) { (void)d; (void)t; (void)c; return 1; }
int libevdev_get_num_slots(const void *d) { (void)d; return 10; }
int libevdev_get_current_slot(const void *d) { (void)d; return 0; }
int libevdev_get_slot_value(const void *d, unsigned s, unsigned c) { (void)d; (void)s; return c == ABS_MT_POSITION_X ? 500 : 700; }
int libevdev_get_abs_maximum(const void *d, unsigned c) { (void)d; (void)c; return 1000; }
/* One event a line: seconds type code value. "wait" is where the kernel has no more, "lost" where it lost some. */
int libevdev_next_event(void *d, unsigned flags, struct input_event *e) {
    char line[80]; double at; int type, code, value;
    (void)d;
    if (flags & 4) return 1;
    if (!fgets(line, sizeof line, stdin)) return -ENODEV;
    if (line[0] == 'w') { lost = 0; return -EAGAIN; }
    if (line[0] == 'l') { lost = 1; e->type = EV_SYN; e->code = SYN_DROPPED; e->value = 0; return 1; }
    sscanf(line, "%lf %d %d %d", &at, &type, &code, &value);
    e->input_event_sec = at; e->input_event_usec = (at - (long)at) * 1e6; e->type = type; e->code = code; e->value = value;
    return lost;
}
"""
# The loop of the evdev driver, and what the X server would hear of it.
DRIVER = r"""
#include <errno.h>
#include <linux/input.h>
#include <stdio.h>
int libevdev_next_event(void *, unsigned, struct input_event *);
int libevdev_has_event_code(const void *, unsigned, unsigned);
static void say(const struct input_event *e) {
    if (e->type == EV_ABS) printf("%s %d ", e->code == ABS_MT_SLOT ? "slot" : e->code == ABS_MT_TRACKING_ID ? "id" : e->code == ABS_MT_POSITION_X ? "x" : e->code == ABS_MT_POSITION_Y ? "y" : "other", e->value);
    else if (e->type == EV_KEY) printf("key%d %d ", e->code, e->value);
    else printf("%s\n", e->code == SYN_REPORT ? "." : "?");
}
int main(int count, char **words) {
    char *device = words[1]; struct input_event e; int rc;
    (void)count;
    printf("%d%d\n", libevdev_has_event_code(device, EV_KEY, BTN_TOOL_FINGER), libevdev_has_event_code(device, EV_KEY, BTN_TOUCH));
    libevdev_next_event(device, 4, &e);
    do {
        while ((rc = libevdev_next_event(device, 2, &e)) == 0) say(&e);
        if (rc == 1) while (libevdev_next_event(device, 1, &e) == 1) say(&e);
        else printf("-\n");
    } while (rc != -ENODEV);
}
"""


class Panel:
    """What the panel reports, the way the kernel tells it: only what changed."""

    def __init__(self):
        self.lines, self.slot, self.places, self.down, self.number = [], 0, {}, {}, 0

    def report(self, at, slot, place=None):
        if slot != self.slot:
            self.slot = slot
            self.lines.append(f"{at} 3 47 {slot}")
        if place is None:
            del self.down[slot]
            self.lines.append(f"{at} 3 57 -1")
        else:
            if slot not in self.down:
                self.number += 1
                self.down[slot] = self.number
                self.lines.append(f"{at} 3 57 {self.number}")
                if len(self.down) == 1:
                    self.lines += [f"{at} 1 330 1", f"{at} 1 325 1"]
            for code, now, before in zip((53, 54), place, self.places.get(slot, (500, 700))):
                if now != before:
                    self.lines.append(f"{at} 3 {code} {now}")
            self.places[slot] = place
            self.lines.append(f"{at} 3 48 7")
        if not self.down:
            self.lines += [f"{at} 1 330 0", f"{at} 1 325 0"]
        self.lines += [f"{at} 0 0 0", "wait"]


class TouchscreenTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.folder = tempfile.TemporaryDirectory()
        cls.addClassCleanup(cls.folder.cleanup)
        root = Path(cls.folder.name)
        (root / "libevdev.c").write_text(LIBEVDEV)
        (root / "driver.c").write_text(DRIVER)
        flags = ["gcc", "-Wall", "-Wextra", "-Werror", "-O1"]
        subprocess.run([*flags, "-shared", "-fPIC", "-o", root / "libevdev.so.2", root / "libevdev.c"], check=True)
        subprocess.run([*flags, "-fsanitize=undefined", "-o", root / "driver", root / "driver.c", SOURCE, "-ldl"], check=True)

    def events(self, lines, device="touch"):
        done = subprocess.run([Path(self.folder.name) / "driver", device], input="".join(f"{line}\n" for line in lines),
                              env={"LD_LIBRARY_PATH": self.folder.name}, capture_output=True, text=True, timeout=20, check=True)
        self.assertEqual(done.stderr, "")
        keys, *reports = done.stdout.splitlines()
        return keys, reports

    def fingers(self, panel):
        """What Xorg hears: (slot, "down" | "move" | "up", place), and that BTN_TOUCH fits."""
        slot, ids, places, heard, button = 0, {}, {}, [], 0
        change, moved = None, False

        def tell():
            """The driver passes on what it has for a finger at the end of a report, and already when a slot is named."""
            nonlocal change, moved
            if change or moved:
                heard.append((slot, change or "move", places.get(slot)))
            change, moved = None, False

        for report in self.events(panel.lines)[1]:
            if report == "-":
                continue
            words = report.removesuffix(".").split()
            for name, value in zip(words[::2], map(int, words[1::2])):
                if name == "slot":
                    tell()
                    slot = value
                elif name == "id" and value >= 0:
                    self.assertNotIn(slot, ids)
                    ids[slot], change = value, "down"
                elif name == "id":
                    del ids[slot]
                    change = "up"
                elif name in "xy":
                    x, y = places.get(slot, (None, None))
                    places[slot] = (value, y) if name == "x" else (x, value)
                    moved = True
                elif name == "key330":
                    button = value
            tell()
            self.assertEqual(button, bool(ids))
        self.assertEqual(ids.keys(), panel.down.keys() & ids.keys())
        return heard

    def test_the_panel_is_a_touchscreen_and_other_devices_stay_as_they_are(self):
        self.assertEqual(self.events([])[0], "01")
        self.assertEqual(self.events(["1 1 115 1", "1 0 0 0"], "keys"), ("11", ["key115 1 .", "-"]))

    def test_a_tap_and_a_drag_pass_at_once(self):
        panel = Panel()
        panel.report(1, 0, (400, 900))
        self.assertEqual(self.fingers(panel), [(0, "down", (400, 900))])
        panel.report(1.1, 0, (401, 900))
        panel.report(1.2, 0)
        panel.report(1.3, 0, (401, 900))
        panel.report(3, 0)
        self.assertEqual(self.fingers(panel), [(0, "down", (400, 900)), (0, "move", (401, 900)), (0, "up", (401, 900)),
                                               (0, "down", (401, 900)), (0, "up", (401, 900))])

    def test_a_first_touch_where_the_kernel_thinks_the_finger_is_already(self):
        panel = Panel()
        panel.report(1, 0, (500, 700))
        panel.report(1.1, 0)
        self.assertEqual(self.fingers(panel), [(0, "down", (500, 700)), (0, "up", (500, 700))])

    def test_the_hand_at_the_edge_does_not_keep_the_buttons_from_working(self):
        for edge in (0, 35, 965, 1000):
            panel = Panel()
            panel.report(1, 0, (edge, 1000))
            panel.report(1.4, 0, (edge + (3 if edge < 500 else -3), 1004))
            panel.report(1.45, 1, (400, 900))
            panel.report(1.5, 1)
            panel.report(9, 1, (420, 900))
            panel.report(9.1, 1)
            # The hand shifts, however far, and leaves.
            panel.report(9.2, 0, (100 if edge < 500 else 900, 1100))
            panel.report(9.3, 0)
            panel.report(9.4, 0, (300, 300))
            panel.report(9.5, 0)
            with self.subTest(edge=edge):
                self.assertEqual(self.fingers(panel), [
                    (1, "down", (400, 900)), (1, "up", (400, 900)), (1, "down", (420, 900)), (1, "up", (420, 900)),
                    (0, "down", (300, 300)), (0, "up", (300, 300))])

    def test_a_swipe_from_the_edge_begins_where_it_began(self):
        panel = Panel()
        panel.report(1, 0, (2, 1000))
        panel.report(1.01, 0, (10, 1000))
        self.assertEqual(self.fingers(panel), [])
        panel.report(1.02, 0, (30, 1001))
        panel.report(1.03, 0, (200, 1002))
        panel.report(1.04, 0)
        self.assertEqual(self.fingers(panel), [(0, "down", (2, 1000)), (0, "move", (30, 1001)), (0, "move", (200, 1002)),
                                               (0, "up", (200, 1002))])

    def test_a_short_tap_at_the_edge_is_a_tap(self):
        panel = Panel()
        panel.report(1, 0, (970, 1000))
        panel.report(1.05, 0, (971, 1001))
        panel.report(1.2, 0)
        self.assertEqual(self.fingers(panel), [(0, "down", (970, 1000)), (0, "move", (971, 1001)), (0, "up", (971, 1001))])

    def test_two_fingers_stay_two_fingers(self):
        panel = Panel()
        panel.report(1, 0, (300, 900))
        panel.report(1.05, 1, (700, 900))
        panel.report(1.1, 0, (200, 900))
        panel.report(1.2, 0)
        panel.report(1.3, 1)
        self.assertEqual(self.fingers(panel), [(0, "down", (300, 900)), (1, "down", (700, 900)), (0, "move", (200, 900)),
                                               (0, "up", (200, 900)), (1, "up", (700, 900))])

    def test_a_finger_that_left_while_reports_were_lost_does_not_stay(self):
        panel = Panel()
        panel.report(1, 0, (300, 900))
        panel.lines.append("lost")
        panel.report(2, 0)
        panel.report(3, 0, (310, 900))
        panel.report(3.1, 0)
        self.assertEqual(self.fingers(panel), [(0, "down", (300, 900)), (0, "up", (300, 900)), (0, "down", (310, 900)),
                                               (0, "up", (310, 900))])


if __name__ == "__main__":
    unittest.main()
