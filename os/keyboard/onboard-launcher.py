#!/usr/bin/python3
"""Starts Onboard with three fixes for typing quickly on a touchscreen.

Onboard 1.4.1 names each touch with str(Gdk.EventSequence). That text includes
the address of a temporary Python object, so the name can change between touch
and release. The release is then ignored: the key stays down, typing stops, and
Onboard refuses to hide until every key is released. Name touches by the GDK
sequence alone, which stays the same for as long as the finger is down.

Onboard also takes two keys pressed within 100 ms for a two-finger gesture that
moves its window, and drops letters until every finger is lifted. The shell
places the keyboard, so that gesture is turned off.

A finger that slips off the keys and is lifted there does not end its press, and
Onboard refuses to hide until another key is tapped. End every press.
"""
import re
import runpy
import shutil
import sys


def sequence_name(value, text=str):
    name = text(value)
    match = re.search(r"\((GdkEventSequence at 0x[0-9a-f]+)\)", name)
    return match.group(1) if match else name


def fix_touch_input(module):
    # The module looks up str() in its own names before the built-in one.
    module.str = sequence_name
    # No time span in which a second finger could start a gesture.
    module.TouchInput.GESTURE_DETECTION_SPAN = 0
    module.TouchInput.DELAY_SEQUENCE_BEGIN = False


def fix_lost_release(module):
    end = module.KeyboardWidget.on_input_sequence_end

    def on_input_sequence_end(self, sequence):
        end(self, sequence)
        if not sequence.active_key:  # the finger is not on a key any more
            self.keyboard.key_up(None, self, sequence)

    module.KeyboardWidget.on_input_sequence_end = on_input_sequence_end


def main():
    program = shutil.which("onboard")
    if program is None:
        sys.exit("Onboard is not installed.")
    from Onboard import TouchInput
    fix_touch_input(TouchInput)
    from Onboard import KeyboardWidget
    fix_lost_release(KeyboardWidget)
    sys.argv[0] = program
    runpy.run_path(program, run_name="__main__")


if __name__ == "__main__":
    main()
