import importlib.util
import calendar
import json
import os
import select
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path
from unittest import mock

spec = importlib.util.spec_from_file_location("clock_service", Path(__file__).with_name("clock-service.py"))
clock = importlib.util.module_from_spec(spec)
spec.loader.exec_module(clock)


EVERY_DAY = list(range(7))


def set_alarm(root, value, now=None, **more):
    """Sets the one alarm that most tests are about."""
    return clock.command(root, "set-alarm", {"id": "a", "time": value, "days": EVERY_DAY, **more}, now=now)


def start_timer(root, seconds, now=None, **more):
    return clock.command(root, "start-timer", {"id": "t", "seconds": seconds, **more}, now=now)


def due(state):
    return state["alarms"][0]["due"]


def texts(state):
    return [one["text"] for one in state["pending"]]


class ClockTestCase(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name) / "data"
        heartbeat_patch = mock.patch.object(clock, "heartbeat", side_effect=lambda root, role: root / role)
        heartbeat_patch.start()
        self.addCleanup(heartbeat_patch.stop)
        # As after a restart, when only the clock is left to go by.
        boot_patch = mock.patch.object(clock, "boot_clock", return_value=(None, None))
        boot_patch.start()
        self.addCleanup(boot_patch.stop)


class ClockServiceTests(ClockTestCase):
    def test_timer_survives_restart_and_queues_once_until_dismissed(self):
        start_timer(self.root, 10, now=100)
        self.assertEqual(clock.command(self.root, "status", now=105)["timers"][0]["due"], 110)
        self.assertEqual(texts(clock.command(self.root, "worker", now=120)), ["Timer finished"])
        self.assertEqual(texts(clock.command(self.root, "worker", now=121)), ["Timer finished"])
        self.assertEqual(clock.command(self.root, "dismiss", now=122)["pending"], [])
        start_timer(self.root, 10, now=130)
        clock.command(self.root, "stop-timer", {"id": "t"}, now=131)
        self.assertEqual(clock.command(self.root, "worker", now=150)["pending"], [])

    def test_only_alerts_that_were_shown_are_dismissed(self):
        self.root.mkdir()
        (self.root / "clock-service.json").write_text(json.dumps({
            "alarm": None, "alarm_due": None, "timer_due": None, "pending": ["a", "b", "c"]}))
        self.assertEqual(texts(clock.command(self.root, "dismiss", 2)), ["c"])

    def test_alarms_ring_with_a_full_storage(self):
        def full(source, _target):
            raise OSError(28, "No space left on device", str(source))
        start_timer(self.root, 10, now=100)
        size = (self.root / "clock-service.json").stat().st_size
        with mock.patch.object(clock.os, "replace", side_effect=full):
            self.assertEqual(texts(clock.command(self.root, "worker", now=110)), ["Timer finished"])
            self.assertEqual(texts(clock.command(self.root, "status")), ["Timer finished"])
            clock.command(self.root, "dismiss")
            self.assertEqual(clock.command(self.root, "worker", now=111)["pending"], [])
            self.assertRaises(OSError, start_timer, self.root / "new", 10)
        self.assertGreaterEqual((self.root / "clock-service.json").stat().st_size, size)
        self.assertEqual(list(self.root.glob("*.tmp")), [])

    def test_the_scheduler_goes_on_after_an_error(self):
        class Stopped(BaseException):
            pass
        with mock.patch.object(clock, "command", side_effect=[OSError("disk"), OSError("disk"), {}]) as command, \
                mock.patch.object(clock.time, "sleep", side_effect=[None, None, Stopped]), \
                mock.patch("sys.stderr") as stderr:
            self.assertRaises(Stopped, clock.run, self.root)
        self.assertEqual(command.call_count, 3)
        self.assertEqual(sum("disk" in str(call) for call in stderr.write.call_args_list), 1)

    def test_a_second_scheduler_waits_until_the_first_has_ended(self):
        script = Path(clock.__file__)
        program = ("import importlib.util, sys, time\nfrom pathlib import Path\n"
                   "spec = importlib.util.spec_from_file_location('clock', sys.argv[1])\n"
                   "clock = importlib.util.module_from_spec(spec)\nspec.loader.exec_module(clock)\n"
                   "with clock.alone(Path(sys.argv[2]), 'run'):\n"
                   "    print('running', flush=True)\n    sys.stdin.read()\n")
        first, second = (subprocess.Popen(
            [sys.executable, "-c", program, str(script), str(self.root)], text=True,
            stdin=subprocess.PIPE, stdout=subprocess.PIPE) for _ in range(2))
        try:
            ready, _, _ = select.select([first.stdout, second.stdout], [], [], 10)
            self.assertEqual(len(ready), 1)
            running, waiting = (first, second) if ready == [first.stdout] else (second, first)
            self.assertEqual(running.stdout.readline(), "running\n")
            self.assertEqual(select.select([waiting.stdout], [], [], 0.5)[0], [])
            running.kill()
            self.assertEqual(waiting.stdout.readline(), "running\n")
        finally:
            for process in (first, second):
                process.kill()
                process.communicate()

    def test_rejects_bad_inputs_without_destroying_schedule(self):
        start_timer(self.root, 5, now=100)
        with self.assertRaises(ValueError):
            start_timer(self.root, 0, now=100)
        with self.assertRaises(ValueError):
            set_alarm(self.root, "24:00", now=100)
        self.assertEqual(clock.command(self.root, "status")["timers"][0]["due"], 105)

    def test_alarm_set_during_current_minute_fires_once(self):
        now = time.time()
        local = time.localtime(now)
        value = "%02d:%02d" % (local.tm_hour, local.tm_min)
        set_alarm(self.root, value, now=now)
        self.assertEqual(texts(clock.command(self.root, "worker", now=now)), ["Alarm · " + clock.clock_face(value)])
        self.assertEqual(texts(clock.command(self.root, "worker", now=now + 1)), ["Alarm · " + clock.clock_face(value)])

    def test_audio_failures_are_persisted_and_clear_after_success(self):
        state = clock.command(self.root, "audio-result", "paplay exited with status 1")
        self.assertIn("status 1", state["audio_error"])
        self.assertIn("status 1", clock.command(self.root, "status")["audio_error"])
        self.assertNotIn("audio_error", clock.command(self.root, "audio-result", ""))

    def test_sound_invocation_and_failures(self):
        process = mock.Mock()
        with mock.patch("subprocess.Popen", return_value=process) as popen:
            player, error = clock.start_alert_sound("alarm-clock-elapsed.oga")
        self.assertIsNone(error)
        self.assertIs(player, process)
        self.assertEqual(popen.call_args.args[0], [
            "/usr/bin/paplay", "/usr/share/sounds/freedesktop/stereo/alarm-clock-elapsed.oga"])
        process.poll.return_value = None
        self.assertEqual(clock.poll_alert_sound(process, 10, 11), (False, None))
        process.poll.return_value = 1
        done, error = clock.poll_alert_sound(process, 10, 11)
        self.assertTrue(done)
        self.assertIn("status 1", error)
        process.poll.return_value = 0
        self.assertEqual(clock.poll_alert_sound(process, 10, 11), (True, None))
        with mock.patch("subprocess.Popen", side_effect=FileNotFoundError("missing")):
            self.assertIn("missing", clock.start_alert_sound("alarm-clock-elapsed.oga")[1])
        process.poll.side_effect = OSError("unavailable")
        self.assertIn("unavailable", clock.poll_alert_sound(process, 10, 11)[1])

    def test_sound_playback_timeout_is_reported(self):
        process = mock.Mock()
        process.poll.return_value = None
        done, error = clock.poll_alert_sound(process, 10, 31)
        self.assertTrue(done)
        self.assertIn("timed out", error)
        process.kill.assert_called_once()

    def test_sound_timeout_reports_cleanup_failure(self):
        process = mock.Mock()
        process.poll.return_value = None
        process.kill.side_effect = OSError("permission denied")
        done, error = clock.poll_alert_sound(process, 10, 31)
        self.assertTrue(done)
        self.assertIn("permission denied", error)

    def test_several_alarms_ring_on_their_own_days(self):
        def at(day, hour, minute):
            return time.mktime((2026, 12, day, hour, minute, 0, 0, 0, -1))
        now = at(4, 20, 0)  # A Friday.
        work = clock.command(self.root, "set-alarm", {
            "id": "work", "time": "07:30", "days": [0, 1, 2, 3, 4], "label": " Get  up ", "snooze": 5}, now=now)
        self.assertEqual(due(work), at(7, 7, 30))
        state = clock.command(self.root, "set-alarm", {"id": "once", "time": "06:00", "days": []}, now=now)
        self.assertEqual([one["id"] for one in state["alarms"]], ["once", "work"])
        state = clock.command(self.root, "worker", now=at(5, 6, 0))
        self.assertEqual(texts(state), ["Alarm \u00b7 6:00 AM"])
        # It was for one morning only.
        self.assertEqual((state["alarms"][0]["on"], state["alarms"][0]["due"]), (False, None))
        clock.command(self.root, "dismiss", 1, now=at(5, 6, 1))
        # Not this Monday.
        state = clock.command(self.root, "skip-alarm", {"id": "work"}, now=at(5, 9, 0))
        self.assertEqual(state["alarms"][1]["due"], at(8, 7, 30))
        state = clock.command(self.root, "skip-alarm", {"id": "work", "skip": False}, now=at(5, 9, 0))
        self.assertEqual(state["alarms"][1]["due"], at(7, 7, 30))
        clock.command(self.root, "skip-alarm", {"id": "work"}, now=at(5, 9, 0))
        self.assertEqual(clock.command(self.root, "worker", now=at(7, 7, 30))["pending"], [])
        state = clock.command(self.root, "worker", now=at(8, 7, 30))
        self.assertEqual(texts(state), ["Get up \u00b7 7:30 AM"])
        self.assertEqual(state["alarms"][1]["due"], at(9, 7, 30))
        self.assertNotIn("skip", state["alarms"][1])
        state = clock.command(self.root, "snooze", 1, now=at(8, 7, 31))
        self.assertEqual((state["pending"], len(state["snoozed"])), ([], 1))
        self.assertEqual(clock.command(self.root, "worker", now=at(8, 7, 35))["pending"], [])
        self.assertEqual(texts(clock.command(self.root, "worker", now=at(8, 7, 36))), ["Get up \u00b7 7:30 AM"])
        state = clock.command(self.root, "snooze", 1, now=at(8, 7, 36))
        state = clock.command(self.root, "unsnooze", {"id": state["snoozed"][0]["id"]}, now=at(8, 7, 37))
        self.assertEqual(state["snoozed"], [])
        clock.command(self.root, "switch-alarm", {"id": "work", "on": False}, now=at(8, 8, 0))
        self.assertEqual(clock.command(self.root, "worker", now=at(9, 7, 30))["pending"], [])
        state = clock.command(self.root, "delete-alarm", {"id": "work"}, now=at(9, 8, 0))
        self.assertEqual([one["id"] for one in state["alarms"]], ["once"])
        for wrong in ({"time": "7:30"}, {"time": "07:30", "days": [7]}, {"time": "07:30", "days": [True]},
                      {"time": "07:30", "snooze": 0}, {}):
            self.assertRaises(ValueError, clock.command, self.root, "set-alarm", wrong)
        self.assertRaises(ValueError, clock.command, self.root, "delete-alarm", {"id": "work"})

    def test_an_alarm_for_one_weekday_can_be_skipped(self):
        now = time.mktime((2026, 12, 4, 20, 0, 0, 0, 0, -1))
        clock.command(self.root, "set-alarm", {"id": "a", "time": "07:30", "days": [6]}, now=now)
        state = clock.command(self.root, "skip-alarm", {"id": "a"}, now=now)
        self.assertEqual(time.localtime(due(state))[:5], (2026, 12, 13, 7, 30))

    def test_timers_run_side_by_side_and_can_be_paused(self):
        start_timer(self.root, 100, now=1000, label="Tea")
        state = clock.command(self.root, "start-timer", {"id": "u", "seconds": 300}, now=1000)
        self.assertEqual(state["soonest"], 100)
        state = clock.command(self.root, "pause-timer", {"id": "t"}, now=1040)
        self.assertEqual((state["timers"][0]["left"], state["soonest"]), (60, 260))
        self.assertEqual(clock.command(self.root, "worker", now=1200)["pending"], [])
        clock.command(self.root, "add-to-timer", {"id": "t", "seconds": 60}, now=1200)
        clock.command(self.root, "go-on-timer", {"id": "t"}, now=1200)
        state = clock.command(self.root, "add-to-timer", {"id": "t", "seconds": 60}, now=1210)
        self.assertEqual((state["timers"][0]["due"], state["timers"][0]["length"]), (1380, 170))
        self.assertEqual(texts(clock.command(self.root, "worker", now=1300)), ["Timer finished"])
        state = clock.command(self.root, "worker", now=1381)
        self.assertEqual(texts(state), ["Timer finished", "Timer finished: Tea"])
        # Later means another minute for both.
        state = clock.command(self.root, "snooze", 2, now=1400)
        self.assertEqual([(one["label"], one["due"]) for one in state["timers"]], [("", 1460), ("Tea", 1460)])
        for wrong in ({"seconds": 0}, {"seconds": 604801}, {"seconds": 1.5}, {"seconds": "9"}, {}):
            self.assertRaises(ValueError, clock.command, self.root, "start-timer", wrong)

    def test_a_timer_does_not_follow_the_clock_while_the_phone_runs(self):
        boot = ["boot-a", 50.0]
        with mock.patch.object(clock, "boot_clock", side_effect=lambda: tuple(boot)):
            start_timer(self.root, 60, now=1000)
            boot[1] = 80.0
            # Somebody sets the clock an hour ahead.
            state = clock.command(self.root, "worker", now=4630)
            self.assertEqual((state["pending"], state["soonest"]), ([], 30))
            boot[1] = 109.9
            self.assertAlmostEqual(clock.pause(clock.command(self.root, "worker", now=900)), 0.1)
            boot[1] = 110.0
            self.assertEqual(texts(clock.command(self.root, "worker", now=900)), ["Timer finished"])
            clock.command(self.root, "dismiss", 1)
            start_timer(self.root, 60, now=1000)
            boot[:] = ["boot-b", 5.0]
            self.assertEqual(clock.command(self.root, "worker", now=1059)["pending"], [])
            self.assertEqual(len(clock.command(self.root, "worker", now=1060)["pending"]), 1)

    def test_reminders_ring_once_however_often_the_calendars_name_them(self):
        wanted = {"reminders": [{"id": "e 1", "due": 200, "text": "Dentist \u00b7 9:00 AM"},
                                {"id": "e 2", "due": 100, "text": "Too late"}], "quiet": ["e 2"]}
        for _ in range(2):
            state = clock.command(self.root, "set-reminders", wanted, now=150)
            self.assertEqual([one["id"] for one in state["reminders"]], ["e 1"])
        self.assertEqual(clock.command(self.root, "worker", now=199)["pending"], [])
        self.assertEqual(texts(clock.command(self.root, "worker", now=200)), ["Dentist \u00b7 9:00 AM"])
        clock.command(self.root, "dismiss", 1, now=201)
        clock.command(self.root, "set-reminders", wanted, now=202)
        self.assertEqual(clock.command(self.root, "worker", now=203)["pending"], [])

    def test_what_old_clock_saved_goes_on(self):
        self.root.mkdir()
        (self.root / "clock-service.json").write_text(json.dumps({
            "alarm": "07:30", "alarm_due": 5000, "timer_due": 3000, "pending": ["Timer finished"],
            "alarm_last_value": "07:30", "alarm_last_date": "1970-01-01"}))
        state = clock.command(self.root, "status", now=2000)
        self.assertEqual((state["alarms"][0]["time"], state["alarms"][0]["days"], due(state)),
                         ("07:30", EVERY_DAY, 5000))
        self.assertEqual(state["alarms"][0]["last_date"], "1970-01-01")
        self.assertEqual(state["soonest"], 1000)
        self.assertEqual(texts(clock.command(self.root, "worker", now=3000)), ["Timer finished"] * 2)
        self.assertIn("timers", json.loads((self.root / "clock-service.json").read_text()))


class PresenterTests(ClockTestCase):
    def setUp(self):
        super().setUp()
        self.runtime = self.root.parent / "runtime"
        self.runtime.mkdir()
        self.players = []
        self.length = 6  # seconds that the sound takes

        def play(name):
            player = mock.Mock(started=self.now, sound=name)
            player.poll.side_effect = lambda: 0 if self.now >= player.started + self.length else None
            self.players.append(player)
            return player, None
        for patcher in (mock.patch.object(clock, "start_alert_sound", side_effect=play),
                        mock.patch.dict(os.environ, {"XDG_RUNTIME_DIR": str(self.runtime)})):
            patcher.start()
            self.addCleanup(patcher.stop)
        self.now = 0
        self.window = mock.Mock()
        self.presenter = clock.Presenter(self.root, self.window)

    def alert(self, late=0):
        now = time.time()
        start_timer(self.root, 1, now=now - late - 1)
        clock.command(self.root, "worker", now=now)

    def pass_time(self, seconds):
        for _ in range(seconds):
            self.presenter.step(self.now)
            self.now += 1

    def screen_requests(self):
        found = sorted(path.name for path in self.runtime.iterdir())
        for path in self.runtime.iterdir():
            path.unlink()
        return found

    def test_an_alert_sounds_until_it_is_answered(self):
        self.pass_time(5)
        self.window.show.assert_not_called()
        self.alert()
        self.pass_time(60)
        self.window.show.assert_called_once_with("Timer finished", "1 MORE MINUTE")
        self.assertEqual(self.screen_requests(), ["tabula-wake-clock"])
        self.assertGreaterEqual(len(self.players), 8)
        self.presenter.answered()
        self.window.close.assert_called_once_with()
        self.players[-1].kill.assert_called_once_with()
        count = len(self.players)
        self.pass_time(20)
        self.assertEqual(len(self.players), count)
        self.window.show.assert_called_once()
        self.assertEqual(clock.command(self.root, "status")["pending"], [])
        # The next one comes as the first did.
        self.alert()
        self.pass_time(3)
        self.assertEqual((self.window.show.call_count, len(self.players)), (2, count + 1))

    def test_an_alert_that_nobody_answers_falls_silent_and_the_next_one_sounds(self):
        self.alert()
        self.pass_time(clock.RING_SECONDS + 30)
        self.assertEqual(self.screen_requests(), ["tabula-rest-clock", "tabula-wake-clock"])
        count = len(self.players)
        self.pass_time(60)
        self.assertEqual(len(self.players), count)
        self.window.close.assert_not_called()
        moment = due(set_alarm(self.root, "07:30"))
        clock.command(self.root, "worker", now=moment)
        self.pass_time(10)
        self.window.show.assert_called_with("Timer finished\nAlarm · 7:30 AM", "SNOOZE")
        self.assertGreater(len(self.players), count)
        self.presenter.answered()
        self.assertEqual(clock.command(self.root, "status")["pending"], [])

    def test_an_alert_that_was_due_while_the_phone_was_off_is_only_shown(self):
        self.alert(late=3 * 3600)
        self.pass_time(30)
        self.window.show.assert_called_once_with("Timer finished", "1 MORE MINUTE")
        self.assertEqual((self.players, self.screen_requests()), ([], []))
        # It rings for the rest of the time if the phone was off only for a moment.
        self.alert(late=clock.RING_SECONDS - 10)
        self.pass_time(30)
        self.assertEqual((len(self.players), self.screen_requests()),
                         (2, ["tabula-rest-clock", "tabula-wake-clock"]))
        self.presenter.answered()
        self.assertEqual(clock.command(self.root, "status")["pending"], [])

    def test_a_reminder_is_heard_once_and_does_not_silence_an_alarm(self):
        def remind(name):
            clock.command(self.root, "set-reminders", {"reminders": [
                {"id": name, "due": time.time(), "text": name}]})
            clock.command(self.root, "worker")
        remind("Dentist")
        self.pass_time(40)
        self.window.show.assert_called_once_with("Dentist", "SNOOZE 10 MIN")
        self.assertEqual([player.sound for player in self.players], ["complete.oga"])
        self.assertEqual(self.screen_requests(), ["tabula-rest-clock", "tabula-wake-clock"])
        self.presenter.answered("snooze")
        self.assertEqual(len(clock.command(self.root, "status")["snoozed"]), 1)
        self.alert()
        self.pass_time(3)
        remind("Lunch")
        self.pass_time(60)
        self.assertGreater(len(self.players), 8)
        self.assertEqual(self.players[-1].sound, "alarm-clock-elapsed.oga")

    def test_the_presenter_looks_when_the_next_one_is_due(self):
        self.assertEqual(self.presenter.step(0), 1)
        clock.command(self.root, "start-timer", {"seconds": 1}, now=time.time() - 0.5)
        self.assertLess(self.presenter.step(1), 0.6)
        clock.command(self.root, "worker", now=time.time() + 1)
        self.assertEqual(self.presenter.step(2), 0.25)

    def test_a_sound_that_fails_is_tried_again_and_reported_once(self):
        self.alert()
        with mock.patch.object(clock, "start_alert_sound", return_value=(None, "no paplay")) as start, \
                mock.patch("sys.stderr"):
            self.pass_time(21)
        self.assertEqual(start.call_count, 4)
        self.window.note.assert_called_once_with("Sound playback failed: no paplay")
        self.assertEqual(clock.command(self.root, "status")["audio_error"], "no paplay")
        self.pass_time(15)
        self.window.note.assert_called_with("")
        self.assertNotIn("audio_error", clock.command(self.root, "status"))

    def test_an_alert_that_cannot_be_dismissed_does_not_come_back(self):
        self.alert()
        self.pass_time(3)
        with mock.patch.object(clock, "command", side_effect=OSError("read-only")):
            self.assertRaises(OSError, self.presenter.answered)
        self.pass_time(5)
        self.window.show.assert_called_once()


class ClockChangeTests(ClockTestCase):
    def setUp(self):
        super().setUp()
        self.environment = mock.patch.dict(os.environ, {"TZ": "UTC0"})
        self.environment.start()
        time.tzset()
        self.addCleanup(self.restore_timezone)
        self.boot_id = "boot-a"
        self.uptime = 100.0
        self.boot_patch = mock.patch.object(
            clock, "boot_clock", side_effect=lambda: (self.boot_id, self.uptime), create=True)
        self.boot_patch.start()
        self.addCleanup(self.boot_patch.stop)

    def restore_timezone(self):
        self.environment.stop()
        time.tzset()

    @staticmethod
    def epoch(day, hour, minute):
        return calendar.timegm((2026, 12, day, hour, minute, 0))

    def test_timezone_change_recalculates_local_deadline(self):
        now = self.epoch(5, 6, 0)
        set_alarm(self.root, "07:30", now=now)
        os.environ["TZ"] = "EST5"
        self.uptime += 60
        state = clock.command(self.root, "worker", now=now + 60)
        self.assertEqual(due(state), self.epoch(5, 12, 30))
        self.assertEqual(state["pending"], [])
        self.uptime += 6 * 3600 + 29 * 60
        state = clock.command(self.root, "worker", now=self.epoch(5, 12, 30))
        self.assertEqual(texts(state), ["Alarm · 7:30 AM"])
        os.environ["TZ"] = "UTC0"
        self.uptime += 1
        state = clock.command(self.root, "worker", now=self.epoch(5, 12, 30) + 1)
        self.assertEqual(due(state), self.epoch(6, 7, 30))
        self.assertEqual(len(state["pending"]), 1)

    def test_timezone_file_change_is_seen_without_environment_change(self):
        self.root.mkdir(parents=True)
        zone = self.root / "zone"
        zone.symlink_to("/usr/share/zoneinfo/UTC")
        os.environ["TZ"] = ":" + str(zone)
        now = self.epoch(5, 6, 0)
        set_alarm(self.root, "07:30", now=now)
        zone.unlink()
        zone.symlink_to("/usr/share/zoneinfo/America/New_York")
        self.uptime += 1
        state = clock.command(self.root, "worker", now=now + 1)
        self.assertEqual(due(state), self.epoch(5, 12, 30))

    def test_the_zone_that_settings_keeps_counts_at_once(self):
        now = self.epoch(5, 6, 0)
        set_alarm(self.root, "07:30", now=now)
        (self.root / "time-zone").write_text("America/New_York\n")
        self.uptime += 1
        self.assertEqual(due(clock.command(self.root, "worker", now=now + 1)), self.epoch(5, 12, 30))
        for other in ("../../etc/passwd", "/etc/passwd", "Nowhere/Land", "", "\u00e4"):
            (self.root / "time-zone").write_text(other)
            clock.command(self.root, "worker", now=now + 2)
            self.assertEqual(os.environ["TZ"], "America/New_York")
        (self.root / "time-zone").write_text("Asia/Tokyo")
        # Another alarm is set before the worker has seen the new zone.
        set_alarm(self.root, "20:00", now=now + 2, id="b")
        self.assertEqual([one["due"] for one in clock.command(self.root, "worker", now=now + 2)["alarms"]],
                         [self.epoch(5, 22, 30), self.epoch(5, 11, 0)])

    def test_forward_clock_jump_does_not_fire_stale_alarm(self):
        now = self.epoch(5, 6, 0)
        set_alarm(self.root, "07:30", now=now)
        self.uptime += 1
        state = clock.command(self.root, "worker", now=self.epoch(5, 10, 0))
        self.assertEqual(state["pending"], [])
        self.assertEqual(due(state), self.epoch(6, 7, 30))

    def test_clock_jump_into_alarm_minute_fires_once(self):
        now = self.epoch(5, 6, 0)
        set_alarm(self.root, "07:30", now=now)
        self.uptime += 1
        now = self.epoch(5, 7, 30) + 10
        self.assertEqual(texts(clock.command(self.root, "worker", now=now)), ["Alarm · 7:30 AM"])
        self.uptime += 1
        self.assertEqual(len(clock.command(self.root, "worker", now=now + 1)["pending"]), 1)

    def test_backward_clock_jump_does_not_repeat_same_day(self):
        now = self.epoch(5, 7, 29)
        set_alarm(self.root, "07:30", now=now)
        self.uptime += 60
        clock.command(self.root, "worker", now=now + 60)
        clock.command(self.root, "dismiss", now=now + 61)
        self.uptime += 1
        state = clock.command(self.root, "worker", now=self.epoch(5, 7, 0))
        self.assertEqual(due(state), self.epoch(6, 7, 30))
        self.uptime += 1800
        self.assertEqual(clock.command(self.root, "worker", now=self.epoch(5, 7, 30))["pending"], [])

    def test_timezone_change_after_firing_does_not_repeat_same_day(self):
        now = self.epoch(5, 7, 29)
        set_alarm(self.root, "07:30", now=now)
        self.uptime += 60
        clock.command(self.root, "worker", now=now + 60)
        clock.command(self.root, "dismiss", now=now + 60)
        os.environ["TZ"] = "EST5"
        self.uptime += 1
        state = clock.command(self.root, "worker", now=now + 61)
        self.assertEqual(due(state), self.epoch(6, 12, 30))
        self.uptime += 5 * 3600 - 1
        state = clock.command(self.root, "worker", now=self.epoch(5, 12, 30))
        self.assertEqual(state["pending"], [])

    def test_timezone_change_while_stopped_skips_old_zone_deadline(self):
        now = self.epoch(5, 6, 0)
        set_alarm(self.root, "07:30", now=now)
        os.environ["TZ"] = "EST5"
        self.boot_id = "boot-b"
        self.uptime = 50
        state = clock.command(self.root, "worker", now=self.epoch(5, 8, 0))
        self.assertEqual(state["pending"], [])
        self.assertEqual(due(state), self.epoch(5, 12, 30))

    def test_overdue_alarm_survives_same_boot_restart(self):
        now = self.epoch(5, 6, 0)
        set_alarm(self.root, "07:30", now=now)
        self.uptime += 2 * 3600
        state = clock.command(self.root, "worker", now=self.epoch(5, 8, 0))
        self.assertEqual(texts(state), ["Alarm · 7:30 AM"])
        self.assertEqual(due(state), self.epoch(6, 7, 30))

    def test_overdue_alarm_survives_normal_reboot(self):
        now = self.epoch(5, 6, 0)
        set_alarm(self.root, "07:30", now=now)
        self.boot_id = "boot-b"
        self.uptime = 50
        state = clock.command(self.root, "worker", now=self.epoch(5, 8, 0))
        self.assertEqual(texts(state), ["Alarm · 7:30 AM"])
        self.assertEqual(due(state), self.epoch(6, 7, 30))
        self.uptime += 1
        self.assertEqual(len(clock.command(self.root, "worker", now=self.epoch(5, 8, 0) + 1)["pending"]), 1)

    def test_pre_upgrade_overdue_alarm_is_preserved(self):
        self.root.mkdir(parents=True)
        (self.root / "clock-service.json").write_text(json.dumps({
            "alarm": "07:30", "alarm_due": self.epoch(5, 7, 30),
            "timer_due": None, "pending": [],
        }), encoding="utf-8")
        state = clock.command(self.root, "worker", now=self.epoch(5, 8, 0))
        self.assertEqual(texts(state), ["Alarm · 7:30 AM"])
        self.assertEqual(due(state), self.epoch(6, 7, 30))

    def test_a_date_from_a_clock_that_was_ahead_does_not_hold_the_alarm_back(self):
        for restarted in (False, True):
            with self.subTest(restarted=restarted):
                if restarted:
                    clock.command(self.root, "delete-alarm", {"id": "a"}, now=self.epoch(5, 5, 0))
                set_alarm(self.root, "07:30", now=self.epoch(5, 6, 0))
                self.uptime += 10
                clock.command(self.root, "worker", now=self.epoch(25, 7, 0))
                self.uptime += 1800
                state = clock.command(self.root, "worker", now=self.epoch(25, 7, 30))
                self.assertEqual(state["alarms"][0]["last_date"], "2026-12-25")
                clock.command(self.root, "dismiss")
                if restarted:
                    self.boot_id, self.uptime = "boot-b", 20
                self.uptime += 10
                state = clock.command(self.root, "worker", now=self.epoch(5, 7, 0))
                self.assertEqual(due(state), self.epoch(5, 7, 30))
                state = set_alarm(self.root, "07:30", now=self.epoch(5, 7, 1))
                self.assertEqual(due(state), self.epoch(5, 7, 30))

    def test_skipped_hour_rings_later_and_repeated_hour_only_fires_once(self):
        os.environ["TZ"] = "America/New_York"
        spring = calendar.timegm((2026, 3, 8, 6, 0, 0))
        set_alarm(self.root, "02:30", now=spring)
        # There is no 2:30 on this day. An hour and a half after 1:00 it is 3:30.
        later = calendar.timegm((2026, 3, 8, 7, 30, 0))
        self.assertEqual(due(clock.command(self.root, "status", now=spring)), later)
        self.uptime += later - spring
        state = clock.command(self.root, "worker", now=later)
        self.assertEqual(texts(state), ["Alarm · 2:30 AM"])
        self.assertEqual(due(state), calendar.timegm((2026, 3, 9, 6, 30, 0)))
        clock.command(self.root, "dismiss")

        fall = calendar.timegm((2026, 11, 1, 5, 40, 0))
        set_alarm(self.root, "01:30", now=fall)
        self.assertEqual(due(clock.command(self.root, "status", now=fall)),
                         calendar.timegm((2026, 11, 1, 6, 30, 0)))
        self.uptime += 50 * 60
        state = clock.command(self.root, "worker", now=fall + 50 * 60)
        self.assertEqual(texts(state), ["Alarm · 1:30 AM"])
        self.uptime += 1
        self.assertEqual(len(clock.command(self.root, "worker", now=fall + 50 * 60 + 1)["pending"]), 1)

        early_root = self.root / "early"
        self.uptime = 100
        early = calendar.timegm((2026, 11, 1, 5, 29, 0))
        set_alarm(early_root, "01:30", now=early)
        self.uptime += 60
        self.assertEqual(len(clock.command(early_root, "worker", now=early + 60)["pending"]), 1)
        self.uptime += 3600
        self.assertEqual(len(clock.command(early_root, "worker", now=early + 3660)["pending"]), 1)


if __name__ == "__main__":
    unittest.main()
