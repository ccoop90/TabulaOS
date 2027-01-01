import importlib.util
import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch
import subprocess
import ctypes
from unittest.mock import Mock

spec = importlib.util.spec_from_file_location("native_host", Path(__file__).with_name("native-app-host.py"))
host = importlib.util.module_from_spec(spec)
spec.loader.exec_module(host)

class NativeAppHostTests(unittest.TestCase):
    def test_dialog_keeps_its_size_until_the_keyboard_reduces_available_space(self):
        bounds = (0, 9, 480, 860)
        self.assertEqual(host.client_bounds(bounds), (0, 0, 480, 860))
        self.assertEqual(host.client_bounds(bounds, (400, 600)), (40, 130, 400, 600))
        self.assertEqual(host.client_bounds((0, 9, 480, 550), (400, 600)), (40, 0, 400, 550))

    def test_surface_hit_testing_uses_the_moved_shell_screen_origin(self):
        x = Mock()
        bounds = (0, 31, 430, 600)
        x.screen_position.return_value = (1600, 331)
        self.assertTrue(host.point_in_surface(x, 123, bounds, 1610, 341))
        self.assertFalse(host.point_in_surface(x, 123, bounds, 10, 41))
        self.assertFalse(host.point_in_surface(x, 123, bounds, 2030, 341))
        x.screen_position.assert_called_with(123, 0, 31)
        x.screen_position.return_value = (-200, -100)
        self.assertTrue(host.point_in_surface(x, 123, bounds, -190, -90))

    def test_backgrounding_hides_and_resumes_the_container(self):
        x = Mock()
        state = host.set_container_backgrounded(x, 123, True, False, [], [])
        self.assertTrue(state)
        self.assertEqual(x.call.call_args_list, [
            unittest.mock.call("XUnmapWindow", 123), unittest.mock.call("XFlush")])
        x.reset_mock()
        state = host.set_container_backgrounded(x, 123, True, state, [], [])
        x.call.assert_not_called()
        state = host.set_container_backgrounded(x, 123, False, state, [], [])
        self.assertFalse(state)
        self.assertNotIn(unittest.mock.call("XMapWindow", 123), x.call.call_args_list)

    def test_backgrounded_children_receive_map_events_on_resume(self):
        x = host.XConnection.__new__(host.XConnection)
        def call(name, *args):
            if name == "XGetWindowAttributes":
                wid, pointer = args
                # The shell already hid the parent; only one child was mapped.
                ctypes.cast(pointer, ctypes.POINTER(host.XWindowAttributes)).contents.map_state = (
                    1 if wid == 42 else 0)
            return 1
        x.call = Mock(side_effect=call)
        x.exists = Mock(return_value=True)
        self.assertFalse(x.mapped(42))
        suspended = []
        host.set_container_backgrounded(x, 123, True, False, [42, 43], suspended)
        self.assertEqual(suspended, [42])
        self.assertEqual(x.call.call_args_list[-3:], [
            unittest.mock.call("XUnmapWindow", 42),
            unittest.mock.call("XUnmapWindow", 123), unittest.mock.call("XFlush")])
        x.call.reset_mock()
        host.set_container_backgrounded(x, 123, False, True, [42, 43], suspended)
        self.assertEqual(suspended, [])
        self.assertEqual(x.call.call_args_list, [
            unittest.mock.call("XMapWindow", 123),
            unittest.mock.call("XMapWindow", 42), unittest.mock.call("XFlush")])

    def test_scoped_theme_preserves_light_dark_and_existing_data_directories(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            for version in ("gtk-3.0", "gtk-4.0"):
                theme = root / "themes" / "Tabula" / version
                theme.mkdir(parents=True)
                for filename in ("gtk.css", "gtk-dark.css"):
                    (theme / filename).touch()
            for source, expected in (("Adwaita", "Tabula"), ("Adwaita:dark", "Tabula:dark")):
                environment = {"GTK_THEME": source, "XDG_DATA_DIRS": "/custom/share:/usr/share"}
                host.configure_gtk_theme(environment, [root])
                self.assertEqual(environment["GTK_THEME"], expected)
                self.assertEqual(environment["XDG_DATA_DIRS"],
                                 f"{root}:/custom/share:/usr/share")
            environment = {"GTK_THEME": "Other"}
            host.configure_gtk_theme(environment, [root])
            self.assertEqual(environment, {"GTK_THEME": "Other"})

    def test_missing_theme_assets_keep_adwaita_and_report_warning(self):
        with tempfile.TemporaryDirectory() as directory:
            environment = {"GTK_THEME": "Adwaita:dark"}
            with patch("sys.stderr") as stderr:
                host.configure_gtk_theme(environment, [Path(directory)])
            self.assertEqual(environment, {"GTK_THEME": "Adwaita:dark"})
            self.assertIn("theme assets are missing", "".join(
                call.args[0] for call in stderr.write.call_args_list))

    def test_native_pointer_subscription_observes_releases_during_gtk_grabs(self):
        x = host.XConnection.__new__(host.XConnection)
        x.display = ctypes.c_void_p(1)
        def call(name, *args):
            if name == "XQueryExtension":
                ctypes.cast(args[1], ctypes.POINTER(ctypes.c_int)).contents.value = 131
            return 1
        x.call = Mock(side_effect=call)
        xi = Mock()
        def query_version(display, major, minor):
            self.assertEqual(ctypes.cast(major, ctypes.POINTER(ctypes.c_int)).contents.value, 2)
            self.assertEqual(ctypes.cast(minor, ctypes.POINTER(ctypes.c_int)).contents.value, 1)
            return 0
        def select_events(display, root, mask_pointer, count):
            mask = ctypes.cast(mask_pointer, ctypes.POINTER(host.InputEventMask)).contents
            self.assertEqual(mask.deviceid, 1)
            # Button release (16), touch begin (22) and touch end (24).
            self.assertEqual(list(mask.mask[:mask.mask_len]), [0, 0, 0x41, 1])
            return 0
        xi.XIQueryVersion.side_effect = query_version
        xi.XISelectEvents.side_effect = select_events
        with patch.object(host.C, "CDLL", return_value=xi):
            x.watch_pointer()
        self.assertEqual(x.pointer_opcode, 131)
        xi.XISelectEvents.assert_called_once()

    def test_native_pointer_selection_uses_left_release_and_frees_event_data(self):
        x = host.XConnection.__new__(host.XConnection)
        x.pointer_opcode, x.root = 131, 1
        raw = host.RawPointerEvent()
        raw.detail = 1
        def call(name, *args):
            if name == "XNextEvent":
                event = ctypes.cast(args[0], ctypes.POINTER(host.XEvent)).contents
                event.cookie.type, event.cookie.extension, event.cookie.evtype = 35, 131, 16
            elif name == "XGetEventData":
                cookie = ctypes.cast(args[0], ctypes.POINTER(host.EventCookie)).contents
                cookie.data = ctypes.addressof(raw)
                return 1
            elif name == "XQueryPointer":
                ctypes.cast(args[3], ctypes.POINTER(ctypes.c_int)).contents.value = 300
                ctypes.cast(args[4], ctypes.POINTER(ctypes.c_int)).contents.value = 105
                return 1
        x.call = Mock(side_effect=call)
        def selections():
            pending = iter([1, 0])
            x.call.side_effect = lambda name, *args: next(pending) if name == "XPending" else call(name, *args)
            return x.pointer_selections()
        self.assertEqual(selections(), [(300, 105)])
        self.assertIn("XFreeEventData", [c.args[0] for c in x.call.call_args_list])
        x.call.reset_mock()
        raw.detail = 3
        self.assertEqual(selections(), [])
        self.assertNotIn("XQueryPointer", [c.args[0] for c in x.call.call_args_list])
        self.assertIn("XFreeEventData", [c.args[0] for c in x.call.call_args_list])

    def touch_connection(self, axes=((0, 23039), (0, 50687))):
        x = host.XConnection.__new__(host.XConnection)
        x.root, x.touches, x.touch_axes = 1, {}, {}
        x.geometry = Mock(return_value=(0, 0, 1440, 3168))
        x.query_touch_axes = Mock(return_value=axes)
        return x

    def touch(self, x, evtype, finger, *position):
        raw = host.RawPointerEvent()
        raw.detail, raw.sourceid = finger, 6
        mask, values = (ctypes.c_ubyte * 1)(3 if position else 0), (ctypes.c_double * 2)(*position)
        raw.valuators_len = 1
        raw.valuators_mask = ctypes.cast(mask, ctypes.POINTER(ctypes.c_ubyte))
        raw.valuators = ctypes.cast(values, ctypes.POINTER(ctypes.c_double))
        return x.touch_selection(evtype, raw)

    def test_touchscreen_tap_selects_where_the_finger_landed(self):
        x = self.touch_connection()
        with patch.dict(os.environ, GDK_SCALE="3"):
            self.assertIsNone(self.touch(x, 22, 303, 4963, 5280))
            # A second finger does not disturb the first one.
            self.assertIsNone(self.touch(x, 22, 304, 16000, 32000))
            self.assertEqual(self.touch(x, 24, 303, 4963 + 40 * 16, 5280), (310, 330))
            self.assertEqual(self.touch(x, 24, 304, 16000, 32000), (1000, 2000))
        self.assertEqual(x.touches, {})
        x.query_touch_axes.assert_called_once_with(6)

    def test_touchscreen_scroll_or_incomplete_touch_selects_nothing(self):
        x = self.touch_connection()
        with patch.dict(os.environ, GDK_SCALE="3"):
            self.touch(x, 22, 1, 4963, 24000)
            self.assertIsNone(self.touch(x, 24, 1, 4963, 24000 - 60 * 16))
            self.assertIsNone(self.touch(x, 24, 2, 4963, 24000))
            self.touch(x, 22, 3)
            self.assertIsNone(self.touch(x, 24, 3, 4963, 24000))
        unknown = self.touch_connection(axes=None)
        self.touch(unknown, 22, 1, 4963, 24000)
        self.assertIsNone(self.touch(unknown, 24, 1, 4963, 24000))

    def test_remembered_field_that_disappeared_is_not_an_error(self):
        editor = Mock()
        editor.get_component_iface.return_value.get_extents.side_effect = host.GLib.Error("gone")
        self.assertFalse(host.editor_still_at(editor, 1, 1))
        self.assertFalse(host.editor_still_at(None, 1, 1))

    def test_pointer_event_dispatch_is_bounded(self):
        x = host.XConnection.__new__(host.XConnection)
        x.pointer_opcode = 131
        x.call = Mock(return_value=1)
        self.assertEqual(x.pointer_selections(), [])
        self.assertEqual(sum(c.args[0] == "XNextEvent" for c in x.call.call_args_list), 64)

    def test_contained_apps_do_not_inherit_session_ambient_capabilities(self):
        libc = Mock()
        libc.prctl.return_value = 0
        host.clear_ambient_capabilities(libc)
        libc.prctl.assert_called_once_with(47, 4, 0, 0, 0)
        libc.prctl.return_value = -1
        self.assertRaises(OSError, host.clear_ambient_capabilities, libc)
        if os.name == "posix":
            script = ("import importlib.util,sys;s=importlib.util.spec_from_file_location('h',sys.argv[1]);"
                      "h=importlib.util.module_from_spec(s);s.loader.exec_module(h);"
                      "h.clear_ambient_capabilities();"
                      "print([l for l in open('/proc/self/status') if l.startswith('CapAmb')][0].split()[1])")
            result = subprocess.run(["python3", "-c", script, str(Path(__file__).with_name("native-app-host.py"))],
                                    capture_output=True, text=True, check=True)
            self.assertEqual(int(result.stdout.strip(), 16), 0)

    def test_zero_ambient_caps_skip_prctl_for_restricted_proot(self):
        with patch.object(host.Path, "read_text", return_value="CapAmb:\t0000000000000000\n"):
            with patch.object(host.C, "CDLL") as cdll:
                host.clear_ambient_capabilities()
        cdll.assert_not_called()

    def test_inaccessible_android_processes_are_ignored_by_session_scan(self):
        inaccessible = Mock()
        inaccessible.name = "12345"
        with patch.object(host.Path, "iterdir", return_value=[inaccessible]), \
                patch.object(host.os, "getsid", side_effect=PermissionError):
            self.assertEqual(host.session_processes(321), [])

    def test_accessibility_dispatch_does_not_starve_window_containment(self):
        context = Mock()
        context.pending.return_value = True
        host.dispatch_accessibility(context)
        self.assertEqual(context.iteration.call_count, 16)
        context.reset_mock()
        context.pending.side_effect = [True, False]
        host.dispatch_accessibility(context)
        context.iteration.assert_called_once_with(False)

    def test_pointer_hit_testing_finds_an_editor_without_a_focus_event(self):
        window, panel, editor = Mock(), Mock(), Mock()
        for node in (window, panel):
            node.get_state_set.return_value.contains.return_value = False
        editor.get_state_set.return_value.contains.return_value = True
        window.get_component_iface.return_value.get_accessible_at_point.return_value = panel
        panel.get_component_iface.return_value.get_accessible_at_point.return_value = editor
        editor.get_component_iface.return_value.get_extents.return_value = Mock(
            x=146, y=89, width=272, height=32)
        self.assertIs(host.editable_at_point(window, 290, 105), editor)
        self.assertIsNone(host.editable_at_point(window, 290, 200))

    def accessible(self, *states, children=(), height=0):
        node = Mock()
        node.get_state_set.return_value.contains.side_effect = lambda state: state in states
        node.get_child_count.return_value = len(children)
        node.get_child_at_index.side_effect = children.__getitem__
        node.get_component_iface.return_value.get_extents.return_value.height = height
        return node

    def test_a_tap_finds_the_text_that_already_has_the_cursor_in_gtk_4(self):
        state = host.Atspi.StateType
        text = self.accessible(state.EDITABLE, state.FOCUSED, state.MULTI_LINE, height=900)
        other = self.accessible(state.EDITABLE, state.MULTI_LINE, height=900)
        app = self.accessible(children=[self.accessible(children=[other]), self.accessible(children=[text])])
        self.assertIs(host.waiting_text(app, 900), text)
        self.assertIsNone(host.waiting_text(app, 950))  # on the buttons above it
        line = self.accessible(state.EDITABLE, state.FOCUSED, height=900)
        self.assertIsNone(host.waiting_text(self.accessible(children=[line]), 20))

    def test_the_keyboard_learns_what_a_field_is_for(self):
        state, role = host.Atspi.StateType, host.Atspi.Role
        for of, states, description, length, expected in (
            (role.TEXT, (state.MULTI_LINE,), "", 3, ("text", False)),
            (role.ENTRY, (), "", 0, ("search", True)),
            (role.ENTRY, (state.MULTI_LINE,), host.PRIVATE, 0, ("private", True)),
            (role.PASSWORD_TEXT, (), host.PRIVATE, 0, ("password", False)),
        ):
            editor = self.accessible(*states)
            editor.get_role.return_value = of
            editor.get_description.return_value = description
            editor.get_text_iface.return_value.get_character_count.return_value = length
            self.assertEqual(host.field_kind(editor), expected)
        editor.get_role.side_effect = host.GLib.Error("gone")
        self.assertEqual(host.field_kind(editor), ("password", False))

    def test_pointer_hit_testing_stops_at_noneditable_leaves(self):
        node = Mock()
        node.get_state_set.return_value.contains.return_value = False
        node.get_component_iface.return_value.get_accessible_at_point.return_value = node
        self.assertIsNone(host.editable_at_point(node, 10, 20))
        node.get_component_iface.return_value = None
        self.assertIsNone(host.editable_at_point(node, 10, 20))

    def test_native_reselection_is_limited_to_the_focused_editable_rectangle(self):
        editor = Mock()
        editor.get_component_iface.return_value.get_extents.return_value = Mock(
            x=10, y=20, width=100, height=30)
        self.assertTrue(host.editable_contains_point(editor, 10, 20))
        self.assertTrue(host.editable_contains_point(editor, 109, 49))
        self.assertFalse(host.editable_contains_point(editor, 110, 49))
        self.assertFalse(host.editable_contains_point(editor, 10, 700))
        editor.get_component_iface.return_value.get_extents.return_value.width = 0
        self.assertFalse(host.editable_contains_point(editor, 10, 20))
        editor.get_component_iface.return_value = None
        with self.assertRaisesRegex(RuntimeError, "accessibility bounds"):
            host.editable_contains_point(editor, 10, 20)

    def test_native_reveal_leaves_visible_focused_field_unchanged(self):
        editor = Mock()
        component = editor.get_component_iface.return_value
        component.get_extents.return_value = Mock(y=100, height=40)
        host.reveal_editor(editor, 200, 80)
        component.scroll_to.assert_not_called()

    def test_native_reveal_uses_nearest_vertical_scrollbar_for_clipped_field(self):
        editor, pane, bar = Mock(), Mock(), Mock()
        component = editor.get_component_iface.return_value
        component.get_extents.return_value = Mock(y=-(2 ** 31), height=40)
        component.scroll_to.return_value = False
        editor.get_parent.return_value = pane
        pane.get_role.return_value = host.Atspi.Role.SCROLL_PANE
        pane.get_child_count.return_value = 1
        pane.get_child_at_index.return_value = bar
        bar.get_role.return_value = host.Atspi.Role.SCROLL_BAR
        bar.get_state_set.return_value.contains.return_value = True
        with patch.object(host.Atspi.Value, "get_current_value", return_value=140), \
             patch.object(host.Atspi.Value, "get_maximum_value", return_value=490), \
             patch.object(host.Atspi.Value, "set_current_value", return_value=True) as set_value:
            host.reveal_editor(editor, 350, 350)
        set_value.assert_called_once_with(bar.get_value_iface.return_value, 490)

    def test_native_reveal_reports_unsupported_scrolling(self):
        editor = Mock()
        component = editor.get_component_iface.return_value
        component.get_extents.return_value = Mock(y=500, height=40)
        component.scroll_to.return_value = False
        editor.get_parent.return_value = None
        with self.assertRaisesRegex(RuntimeError, "cannot scroll"):
            host.reveal_editor(editor, 350, 190)

    def test_literal_path_and_separate_office_profile(self):
        path = Path("/tmp/-notes ; $(touch injected).docx")
        command = host.command_for("office", path, Path("/tmp/private profile"))
        self.assertEqual(command[-1], str(path))
        self.assertIn("-env:UserInstallation=file:///tmp/private%20profile", command)

    def test_routing_never_uses_a_shell(self):
        for kind in host.APP_NAMES:
            command = host.command_for(kind, Path("/tmp/file"), Path("/tmp/profile"))
            self.assertIsInstance(command, list)
            self.assertEqual(command[-1], "/tmp/file")
        self.assertRaises(ValueError, host.command_for, "unknown", Path("/tmp/file"), Path("/tmp/profile"))

    def test_programs_that_open_files_are_installed(self):
        installer = Path(__file__).parents[1] / "os/oneplus12/install-runtime.sh"
        packages = subprocess.run(["sh", str(installer), "", "--packages"],
                                  capture_output=True, text=True, check=True).stdout.split()
        for kind in ("office", "pdf", "text", "media", "archive"):
            program = host.command_for(kind, Path("/tmp/file"), Path("/tmp/profile"))[0]
            self.assertIn(program, packages)

    def test_windows_nobody_claims_are_shown_once_after_a_second(self):
        waiting = {}
        self.assertEqual(host.unclaimed_too_long(waiting, ["0x1"], 10.0), [])
        self.assertEqual(host.unclaimed_too_long(waiting, ["0x1", "0x2"], 10.9), [])
        self.assertEqual(host.unclaimed_too_long(waiting, ["0x1", "0x2"], 11.0), ["0x1"])
        self.assertEqual(host.unclaimed_too_long(waiting, ["0x1"], 20.0), [])
        # An app took the second one in, so its time starts again if it comes back.
        self.assertEqual(host.unclaimed_too_long(waiting, ["0x1", "0x2"], 21.0), [])

    def test_windowless_resident_apps_are_stopped_after_grace(self):
        self.assertIsNone(host.windowless_action(None, 100.0))
        self.assertIsNone(host.windowless_action(100.0, 104.9))
        self.assertEqual(host.windowless_action(100.0, 105.0), "term")
        self.assertEqual(host.windowless_action(100.0, 110.0), "kill")

    def test_client_apps_use_no_shell(self):
        self.assertEqual(host.client_command_for("files"), ["thunar", str(Path.home())])
        self.assertEqual(host.client_command_for("remus"), ["tabula-remus"])
        for kind in host.CLIENT_APPS:
            command = host.client_command_for(kind)
            self.assertIsInstance(command, list)
            self.assertIn(command[0], host.required_executables(command))
        self.assertTrue(set(host.CLIENT_APPS).isdisjoint(host.APP_NAMES))
        self.assertRaises(ValueError, host.client_command_for, "unknown")

    def test_replacement_apps_are_launched_directly(self):
        for kind, executable in (("calendar", "gnome-calendar"),
                                 ("clock", "gnome-clocks"),
                                 ("weather", "gnome-weather"),
                                 ("settings", "gnome-control-center")):
            with self.subTest(kind=kind):
                self.assertEqual(host.client_command_for(kind), [executable])

    def test_process_ownership_limits_captured_windows(self):
        self.assertTrue(host.belongs_to(os.getpid(), os.getpid()))
        self.assertFalse(host.belongs_to(os.getpid(), 99999999))
        self.assertFalse(host.belongs_to(99999999, os.getpid()))

    def test_service_dialog_must_be_transient_for_a_captured_same_user_window(self):
        x = Mock()
        owners = {"0x123": 10}
        x.transient_for.return_value = 0x123
        self.assertEqual(host.transient_owner(x, "0x456", os.getpid(), owners), 10)
        x.transient_for.return_value = 0x999
        self.assertIsNone(host.transient_owner(x, "0x456", os.getpid(), owners))
        x.transient_for.return_value = 0x123
        self.assertIsNone(host.transient_owner(x, "0x456", 99999999, owners))
        with patch.object(host.os, "getuid", return_value=-1):
            self.assertIsNone(host.transient_owner(x, "0x456", os.getpid(), owners))

    def test_reparented_reader_remains_owned_by_launch_session(self):
        with patch.object(host, "belongs_to", return_value=False), patch.object(host.os, "getsid", return_value=123):
            self.assertTrue(host.owns_process(456, 123))
            self.assertFalse(host.owns_process(456, 999))
        with patch.object(host, "belongs_to", return_value=False), patch.object(host.os, "getsid", side_effect=ProcessLookupError):
            self.assertFalse(host.owns_process(456, 123))

    def test_launcher_exit_keeps_child_session_trackable(self):
        host.become_subreaper()
        launcher = subprocess.Popen(["/bin/sh", "-c", "sleep 1 &"], start_new_session=True)
        launcher.wait(timeout=5)
        self.assertTrue(host.session_processes(launcher.pid))
        import time
        deadline = time.monotonic() + 5
        while host.session_processes(launcher.pid) and time.monotonic() < deadline:
            host.reap_session(launcher.pid)
            time.sleep(0.05)
        self.assertFalse(host.session_processes(launcher.pid))

    def test_valid_and_invalid_viewport_geometry(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "surface"
            path.write_text("28,162,470,510")
            self.assertEqual(host.geometry_from(path), (28, 162, 470, 510))
            for value in ["1,2", "1,2,0,500", "1,2,500,-1", "invalid"]:
                path.write_text(value)
                self.assertRaises(ValueError, host.geometry_from, path)

    def test_app_fills_only_mobile_os_surface(self):
        x = Mock()
        with patch.object(host, "checked") as run, patch.object(host, "wait_for_withdrawal") as withdraw:
            self.assertEqual(host.contain_window(x, "0x123", 999, (0, 0, 430, 868)), 0x123)
            withdraw.assert_called_once_with(x, "0x123")
            x.call.assert_any_call("XReparentWindow", 0x123, 999, 0, 0)
            x.call.assert_any_call("XMoveResizeWindow", 0x123, 0, 0, 430, 868)
            x.call.assert_any_call("XSync", 0)
            self.assertFalse(any("fullscreen" in str(call) for call in run.call_args_list))

    def test_host_failure_is_reported(self):
        with patch.object(host, "wait_for_withdrawal"), patch.object(host, "checked", side_effect=subprocess.CalledProcessError(1, ["xdotool"])):
            self.assertRaises(subprocess.CalledProcessError, host.contain_window, Mock(), "0x123", 999, (0, 0, 430, 868))

    def test_window_manager_withdrawal_failure_is_reported(self):
        x = Mock()
        x.call.return_value = 1
        with patch.object(host, "window_list", return_value=[("0x123", 10)]), \
                patch.object(host.time, "monotonic", side_effect=[0, 11]):
            self.assertRaises(RuntimeError, host.wait_for_withdrawal, x, "0x123")

    def test_windows_are_read_from_the_window_manager_without_starting_a_program(self):
        x = host.XConnection.__new__(host.XConnection)
        x.root, x.lib = 1, Mock()
        atoms = {b"_NET_CLIENT_LIST": 10, b"_NET_WM_PID": 11}
        properties = {(1, 10): (ctypes.c_ulong * 2)(0x1a00003, 0x2200007),
                      (0x1a00003, 11): (ctypes.c_ulong * 1)(4321)}

        def call(name, *args):
            if name == "XInternAtom":
                return atoms[args[0]]
            window, atom = args[:2]
            found = properties.get((window, atom), ())
            size, count, data = args[7]._obj, args[8]._obj, args[10]._obj
            size.value, count.value = 32 if found else 0, len(found)
            if found:
                data.contents = ctypes.c_ulong.from_buffer(found)
            return 0
        x.call = call
        with patch.object(host.subprocess, "run") as run:
            # The second window does not say which process it belongs to.
            self.assertEqual(host.window_list(x), [("0x01a00003", 4321), ("0x02200007", 0)])
            run.assert_not_called()
        self.assertEqual(x.lib.XFree.call_count, 2)
        x.call = lambda name, *args: 1  # The window has gone.
        self.assertEqual(x.numbers(5, b"_NET_WM_PID"), [])

    def test_state_that_could_not_be_written_is_written_later(self):
        with tempfile.TemporaryDirectory() as folder, patch("sys.stderr") as stderr:
            state = host.StateFile(Path(folder) / "surface-1-notes.input")
            obstacle = Path(folder) / "surface-1-notes.input.tmp"
            obstacle.mkdir()
            state.publish("1 0 5")
            for _ in range(3):
                state.publish()
            self.assertFalse(state.path.exists())
            self.assertEqual(sum("cannot write" in str(call) for call in stderr.write.call_args_list), 1)
            obstacle.rmdir()
            state.publish()
            self.assertEqual(state.path.read_text(), "1 0 5")
            state.publish("2 0 5")
            self.assertEqual(state.path.read_text(), "2 0 5")
            state.remove()
            self.assertEqual(list(Path(folder).iterdir()), [])

    def test_failures_show_the_end_of_what_the_app_printed(self):
        with tempfile.TemporaryFile("w+b", buffering=0) as output:
            output.write(b"a warning\n" * 500 + b"cannot open display\n")
            self.assertTrue(host.last_words(output).endswith("a warning\ncannot open display\n"))
            # The app goes on writing where it was.
            output.write(b"more\n")
            self.assertTrue(host.last_words(output).endswith("cannot open display\nmore\n"))

    def test_window_destroyed_during_startup_is_not_contained(self):
        x = Mock()
        x.call.return_value = 0
        self.assertFalse(host.wait_for_withdrawal(x, "0x123"))
        with patch.object(host, "wait_for_withdrawal", return_value=False):
            self.assertIsNone(host.contain_window(x, "0x123", 999, (0, 0, 430, 868)))

    def test_focus_errors_are_only_ignored_for_destroyed_windows(self):
        x = Mock()
        with patch.object(host, "checked", side_effect=RuntimeError("BadWindow")):
            x.exists.return_value = False
            self.assertFalse(host.activate_window(x, 0x123))
            x.exists.return_value = True
            self.assertRaises(RuntimeError, host.activate_window, x, 0x123)

    def test_shell_window_search_is_repeated_when_it_misses(self):
        miss = subprocess.CompletedProcess([], 1, "", "")
        found = subprocess.CompletedProcess([], 0, "42\n", "")
        with patch.object(host.subprocess, "run", side_effect=[miss, miss, found]), \
                patch.object(host.time, "sleep"):
            self.assertEqual(host.parent_window(), 42)
        with patch.object(host.subprocess, "run", return_value=miss):
            self.assertRaisesRegex(RuntimeError, "found 0", host.parent_window, 0)

    def test_focused_field_takes_typing_from_the_shell_but_not_a_prompt(self):
        x = Mock()
        with patch.object(host, "activate_window", return_value=True) as activate:
            self.assertEqual(host.reclaim_editor_focus(x, 10, 20, "10"), "20")
            activate.assert_called_once_with(x, 20)
            activate.reset_mock()
            self.assertEqual(host.reclaim_editor_focus(x, 10, 20, "20"), "20")
            self.assertEqual(host.reclaim_editor_focus(x, 10, 20, "99"), "99")
            activate.assert_not_called()
            activate.return_value = False
            self.assertEqual(host.reclaim_editor_focus(x, 10, 20, "10"), "10")

    def test_hidden_startup_window_is_tracked_without_forcing_focus(self):
        x = Mock()
        x.mapped.return_value = False
        with patch.object(host, "checked") as run, \
                patch.object(host, "wait_for_withdrawal", return_value=True):
            self.assertEqual(host.contain_window(x, "0x123", 999, (0, 0, 430, 868)), 0x123)
            self.assertFalse(any("windowfocus" in str(call) for call in run.call_args_list))

    def test_failed_commands_report_stderr(self):
        failure = subprocess.CalledProcessError(1, ["xdotool"], stderr="BadMatch")
        with patch.object(host.subprocess, "run", side_effect=failure):
            with self.assertRaisesRegex(RuntimeError, "BadMatch"):
                host.checked("xdotool", "windowfocus", "123")

    def test_client_message_fits_x11_storage(self):
        self.assertLessEqual(ctypes.sizeof(host.ClientMessage), ctypes.sizeof(host.XEvent))

    def test_native_auto_activation_requires_owned_editable_field(self):
        source = Mock()
        source.get_process_id.return_value = os.getpid()
        source.get_state_set.return_value.contains.return_value = True
        self.assertTrue(host.editable_source(source, os.getpid()))
        self.assertFalse(host.editable_source(source, 99999999))
        source.get_state_set.return_value.contains.return_value = False
        self.assertFalse(host.editable_source(source, os.getpid()))

    def test_destroyed_window_is_not_kept_as_keyboard_target(self):
        x = host.XConnection.__new__(host.XConnection)
        x.call = Mock(return_value=0)
        self.assertIsNone(x.geometry(0x123))
        self.assertFalse(x.exists(0x123))

if __name__ == "__main__":
    unittest.main()
