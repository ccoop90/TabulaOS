#!/usr/bin/python3
"""Use GNOME's secure keyring dialog with keys inside its exclusive input grab."""
import subprocess
import sys

import gi

gi.require_version("Gcr", "3")
gi.require_version("Gdk", "3.0")
gi.require_version("GdkX11", "3.0")
gi.require_version("GcrUi", "3")
gi.require_version("Gtk", "3.0")
from gi.repository import Gcr, GcrUi, Gdk, GdkX11, Gio, GObject, Gtk


def attach_to_shell(dialog):
    # Openbox stacks focused fullscreen windows above even "always on top"
    # windows. A parentless prompt would grab input behind the shell.
    if dialog.props.caller_window:
        return
    try:
        windows = subprocess.check_output(
            ["xdotool", "search", "--onlyvisible", "--class", "^mobile-os-shell$"],
            text=True, timeout=2).split()
    except (OSError, subprocess.SubprocessError) as error:
        print(f"Keyring prompt: cannot locate shell: {error}", file=sys.stderr)
        return
    if len(windows) == 1:
        dialog.props.caller_window = windows[0]
    else:
        print("Keyring prompt: expected one visible shell window", file=sys.stderr)


def keyboard_windows():
    try:
        found = subprocess.run(["xdotool", "search", "--onlyvisible", "--name", "^Onboard$"],
                               capture_output=True, text=True, timeout=2).stdout.split()
        # xdotool ignores case, so Onboard's helper windows named "onboard" match too.
        return [window for window in found if subprocess.run(
            ["xdotool", "getwindowname", window],
            capture_output=True, text=True, timeout=2).stdout.strip() == "Onboard"]
    except (OSError, subprocess.SubprocessError) as error:
        print(f"Keyring prompt: cannot find the normal keyboard: {error}", file=sys.stderr)
        return []


def move_keyboard(dialog, action):
    # The grab blocks the normal keyboard, which stays above every managed window.
    # Put it underneath while the prompt is open, so only working keys are visible.
    display = dialog.get_display()
    display.error_trap_push()  # The keyboard can close in the meantime.
    for window in keyboard_windows():
        keyboard = GdkX11.X11Window.foreign_new_for_display(display, int(window))
        if keyboard is not None:
            getattr(keyboard, action)()
    display.sync()
    display.error_trap_pop_ignored()


def on_touch(button, event, action):
    # A GTK button follows one finger at a time, so letters typed with overlapping
    # fingers would be lost. Act when each finger lands, before the button sees it.
    if event.type == Gdk.EventType.TOUCH_BEGIN:
        button.set_state_flags(Gtk.StateFlags.ACTIVE, False)
        action(button)
    elif event.type in (Gdk.EventType.TOUCH_END, Gdk.EventType.TOUCH_CANCEL):
        if not (isinstance(button, Gtk.ToggleButton) and button.get_active()):
            button.unset_state_flags(Gtk.StateFlags.ACTIVE)
    return True


def select_field(gesture, _presses, _x, _y, entry):
    # GTK would show a paste bubble over the next field, and it would take that field's tap.
    entry.grab_focus_without_selecting()
    entry.set_position(-1)
    gesture.set_state(Gtk.EventSequenceState.CLAIMED)


def fields(widget):
    if isinstance(widget, Gtk.Entry):
        yield widget
    elif isinstance(widget, Gtk.Container):
        for child in widget.get_children():
            yield from fields(child)


def fill_screen(dialog):
    area = dialog.get_display().get_monitor(0).get_geometry()
    dialog.set_size_request(area.width, area.height)


def new_prompt(_service):
    dialog = GcrUi.PromptDialog()
    dialog.connect("realize", attach_to_shell)
    # GCR can hide and show the same dialog again.
    dialog.connect("map", move_keyboard, "lower")
    dialog.connect("unmap", move_keyboard, "raise_")
    fill_screen(dialog)
    dialog.field_gestures = []
    for entry in fields(dialog.get_content_area()):
        gesture = Gtk.GestureMultiPress.new(entry)
        gesture.set_propagation_phase(Gtk.PropagationPhase.CAPTURE)
        gesture.connect("pressed", select_field, entry)
        dialog.field_gestures.append(gesture)
    keyboard = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=4)
    # Keep the keys at the bottom, where the normal keyboard is.
    dialog.get_content_area().pack_end(keyboard, False, False, 6)
    keyboard.pack_start(Gtk.Label(label="Tap a field to type. Cancel returns to the app."),
                        False, False, 0)
    style = Gtk.CssProvider()
    style.load_from_data(b"button { min-width: 0; min-height: 52px; padding: 0; }")
    shift = Gtk.ToggleButton(label="Shift", can_focus=False)
    symbols = Gtk.ToggleButton(label="#+=", can_focus=False)
    rows = ("1234567890", "qwertyuiop", "asdfghjkl", "zxcvbnm")
    punctuation = ("!@#$%^&*()", "-_=+[]{}\\|", ";:'\",.<>/", "?`~")
    letters = []

    def update_keys(_button):
        for row, keys in enumerate(letters):
            text = punctuation[row] if symbols.get_active() else rows[row]
            if shift.get_active():
                text = text.upper()
            for index, button in enumerate(keys):
                button.set_sensitive(index < len(text))
                button.set_label(text[index:index + 1])

    def type_key(button):
        # GCR owns the secure buffers, confirmation, and Secret Service exchange.
        entry = dialog.get_focus()
        if not isinstance(entry, Gtk.Entry):
            return
        if button is erase:
            entry.emit("backspace")
        else:
            entry.emit("insert-at-cursor", " " if button is space else button.get_label())
            shift.set_active(False)

    def add_row(buttons):
        row = Gtk.Box(spacing=3, homogeneous=True)
        keyboard.pack_start(row, False, False, 0)
        for button in buttons:
            button.set_focus_on_click(False)
            button.get_style_context().add_provider(style, Gtk.STYLE_PROVIDER_PRIORITY_APPLICATION)
            row.pack_start(button, True, True, 0)
            if button in (shift, symbols):
                button.connect("touch-event", on_touch,
                               lambda toggle: toggle.set_active(not toggle.get_active()))
            else:
                button.connect("touch-event", on_touch, type_key)
                button.connect("clicked", type_key)

    space = Gtk.Button(label="Space", can_focus=False)
    erase = Gtk.Button(label="Delete", can_focus=False)
    for text in rows:
        keys = [Gtk.Button(label=char, can_focus=False) for char in text]
        letters.append(keys)
        add_row(keys)
    add_row((shift, symbols, space, erase))
    shift.connect("toggled", update_keys)
    symbols.connect("toggled", update_keys)
    keyboard.show_all()
    dialog.bind_property("password-visible", keyboard, "visible", GObject.BindingFlags.SYNC_CREATE)
    return dialog


def main():
    service = Gcr.SystemPrompter.new(Gcr.SystemPrompterMode.SINGLE, GcrUi.PromptDialog)
    service.connect("new-prompt", new_prompt)
    bus = Gio.bus_get_sync(Gio.BusType.SESSION, None)
    service.register(bus)
    owner = Gio.bus_own_name_on_connection(
        bus, "org.gnome.keyring.SystemPrompter", Gio.BusNameOwnerFlags.DO_NOT_QUEUE,
        None, lambda *_: Gtk.main_quit())
    try:
        Gtk.main()
    finally:
        service.unregister(True)
        Gio.bus_unown_name(owner)


if __name__ == "__main__":
    main()
