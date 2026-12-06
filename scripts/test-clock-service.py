import importlib.util
import calendar
import json
import os
import shutil
import time
import unittest
import uuid
from pathlib import Path
from unittest import mock

spec = importlib.util.spec_from_file_location("clock_service", Path(__file__).with_name("clock-service.py"))
clock = importlib.util.module_from_spec(spec)
spec.loader.exec_module(clock)


class ClockTestCase(unittest.TestCase):
    def setUp(self):
        self.root = Path.cwd() / (".clock-test-" + uuid.uuid4().hex)
        # Windows can exercise persistence and scheduling, but not Linux locking.
        if clock.fcntl is None:
            self.lock_patch = mock.patch.object(clock, "fcntl", mock.Mock(LOCK_EX=1))
            self.lock_patch.start()
            self.addCleanup(self.lock_patch.stop)
        self.heartbeat_patch = mock.patch.object(clock, "heartbeat", side_effect=lambda root, role: root / role)
        self.heartbeat_patch.start()

    def tearDown(self):
        self.heartbeat_patch.stop()
        shutil.rmtree(self.root, ignore_errors=True)


class ClockServiceTests(ClockTestCase):
    def test_timer_survives_restart_and_queues_once_until_dismissed(self):
        clock.command(self.root, "start-timer", "10", now=100)
        self.assertEqual(clock.command(self.root, "status", now=105)["timer_due"], 110)
        self.assertEqual(clock.command(self.root, "worker", now=120)["pending"], ["Timer finished"])
        self.assertEqual(clock.command(self.root, "worker", now=121)["pending"], ["Timer finished"])
        self.assertEqual(clock.command(self.root, "dismiss", now=122)["pending"], [])
        clock.command(self.root, "start-timer", "10", now=130)
        clock.command(self.root, "stop-timer", now=131)
        self.assertEqual(clock.command(self.root, "worker", now=150)["pending"], [])

    def test_legacy_alarm_migrates_and_missed_alarm_is_queued(self):
        boot = mock.patch.object(clock, "boot_clock", return_value=(None, None))
        boot.start()
        self.addCleanup(boot.stop)
        legacy = self.root / "state"
        legacy.mkdir(parents=True)
        local = time.localtime()
        value = "%02d:%02d" % (local.tm_hour, local.tm_min)
        (legacy / "clock-alarm.txt").write_text(value, encoding="utf-8")
        status = clock.command(self.root, "status")
        self.assertEqual(status["alarm"], value)
        due = status["alarm_due"]
        status = clock.command(self.root, "worker", now=due + 60)
        self.assertEqual(status["pending"], ["Daily alarm: " + value])
        self.assertGreater(status["alarm_due"], due + 60)
        clock.command(self.root, "set-alarm", "off", now=due + 61)
        self.assertIsNone(clock.command(self.root, "status")["alarm_due"])

    def test_invalid_legacy_alarm_is_reported_until_corrected(self):
        legacy = self.root / "state"
        legacy.mkdir(parents=True)
        (legacy / "clock-alarm.txt").write_text("24:90", encoding="utf-8")
        status = clock.command(self.root, "status")
        self.assertTrue(status["alarm_legacy_invalid"])
        self.assertIsNone(status["alarm"])
        self.assertTrue(clock.command(self.root, "worker")["alarm_legacy_invalid"])
        with self.assertRaises(ValueError):
            clock.command(self.root, "set-alarm", "bad")
        self.assertTrue(clock.command(self.root, "status")["alarm_legacy_invalid"])
        self.assertNotIn("alarm_legacy_invalid", clock.command(self.root, "set-alarm", "off"))
        self.assertNotIn("alarm_legacy_invalid", clock.command(self.root, "status"))

    def test_legacy_off_is_a_valid_disabled_alarm(self):
        legacy = self.root / "state"
        legacy.mkdir(parents=True)
        (legacy / "clock-alarm.txt").write_text(" OFF \n", encoding="utf-8")
        status = clock.command(self.root, "status")
        self.assertIsNone(status["alarm"])
        self.assertIsNone(status["alarm_due"])
        self.assertNotIn("alarm_legacy_invalid", status)

    def test_invalid_legacy_alarm_can_be_replaced_by_a_time(self):
        legacy = self.root / "state"
        legacy.mkdir(parents=True)
        (legacy / "clock-alarm.txt").write_text("", encoding="utf-8")
        self.assertTrue(clock.command(self.root, "status")["alarm_legacy_invalid"])
        status = clock.command(self.root, "set-alarm", "07:30")
        self.assertEqual(status["alarm"], "07:30")
        self.assertNotIn("alarm_legacy_invalid", status)

    def test_rejects_bad_inputs_without_destroying_schedule(self):
        clock.command(self.root, "start-timer", "5", now=100)
        with self.assertRaises(ValueError):
            clock.command(self.root, "start-timer", "0", now=100)
        with self.assertRaises(ValueError):
            clock.command(self.root, "set-alarm", "24:00", now=100)
        self.assertEqual(clock.command(self.root, "status")["timer_due"], 105)

    def test_alarm_set_during_current_minute_fires_once(self):
        now = time.time()
        local = time.localtime(now)
        value = "%02d:%02d" % (local.tm_hour, local.tm_min)
        clock.command(self.root, "set-alarm", value, now=now)
        self.assertEqual(clock.command(self.root, "worker", now=now)["pending"], ["Daily alarm: " + value])
        self.assertEqual(clock.command(self.root, "worker", now=now + 1)["pending"], ["Daily alarm: " + value])

    def test_audio_failures_are_persisted_and_clear_after_success(self):
        state = clock.command(self.root, "audio-result", "paplay exited with status 1")
        self.assertIn("status 1", state["audio_error"])
        self.assertIn("status 1", clock.command(self.root, "status")["audio_error"])
        self.assertNotIn("audio_error", clock.command(self.root, "audio-result", ""))

    def test_sound_invocation_and_failures(self):
        process = mock.Mock()
        with mock.patch("subprocess.Popen", return_value=process) as popen:
            player, error = clock.start_alert_sound()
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
            self.assertIn("missing", clock.start_alert_sound()[1])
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


@unittest.skipUnless(hasattr(time, "tzset"), "timezone-change tests require POSIX tzset")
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
        clock.command(self.root, "set-alarm", "07:30", now=now)
        os.environ["TZ"] = "EST5"
        self.uptime += 60
        state = clock.command(self.root, "worker", now=now + 60)
        self.assertEqual(state["alarm_due"], self.epoch(5, 12, 30))
        self.assertEqual(state["pending"], [])
        self.uptime += 6 * 3600 + 29 * 60
        state = clock.command(self.root, "worker", now=self.epoch(5, 12, 30))
        self.assertEqual(state["pending"], ["Daily alarm: 07:30"])
        os.environ["TZ"] = "UTC0"
        self.uptime += 1
        state = clock.command(self.root, "worker", now=self.epoch(5, 12, 30) + 1)
        self.assertEqual(state["alarm_due"], self.epoch(6, 7, 30))
        self.assertEqual(len(state["pending"]), 1)

    def test_timezone_file_change_is_seen_without_environment_change(self):
        self.root.mkdir(parents=True)
        zone = self.root / "zone"
        zone.symlink_to("/usr/share/zoneinfo/UTC")
        os.environ["TZ"] = ":" + str(zone)
        now = self.epoch(5, 6, 0)
        clock.command(self.root, "set-alarm", "07:30", now=now)
        zone.unlink()
        zone.symlink_to("/usr/share/zoneinfo/America/New_York")
        self.uptime += 1
        state = clock.command(self.root, "worker", now=now + 1)
        self.assertEqual(state["alarm_due"], self.epoch(5, 12, 30))

    def test_forward_clock_jump_does_not_fire_stale_alarm(self):
        now = self.epoch(5, 6, 0)
        clock.command(self.root, "set-alarm", "07:30", now=now)
        self.uptime += 1
        state = clock.command(self.root, "worker", now=self.epoch(5, 10, 0))
        self.assertEqual(state["pending"], [])
        self.assertEqual(state["alarm_due"], self.epoch(6, 7, 30))

    def test_clock_jump_into_alarm_minute_fires_once(self):
        now = self.epoch(5, 6, 0)
        clock.command(self.root, "set-alarm", "07:30", now=now)
        self.uptime += 1
        now = self.epoch(5, 7, 30) + 10
        self.assertEqual(clock.command(self.root, "worker", now=now)["pending"], ["Daily alarm: 07:30"])
        self.uptime += 1
        self.assertEqual(len(clock.command(self.root, "worker", now=now + 1)["pending"]), 1)

    def test_backward_clock_jump_does_not_repeat_same_day(self):
        now = self.epoch(5, 7, 29)
        clock.command(self.root, "set-alarm", "07:30", now=now)
        self.uptime += 60
        clock.command(self.root, "worker", now=now + 60)
        clock.command(self.root, "dismiss", now=now + 61)
        self.uptime += 1
        state = clock.command(self.root, "worker", now=self.epoch(5, 7, 0))
        self.assertEqual(state["alarm_due"], self.epoch(6, 7, 30))
        self.uptime += 1800
        self.assertEqual(clock.command(self.root, "worker", now=self.epoch(5, 7, 30))["pending"], [])

    def test_timezone_change_after_firing_does_not_repeat_same_day(self):
        now = self.epoch(5, 7, 29)
        clock.command(self.root, "set-alarm", "07:30", now=now)
        self.uptime += 60
        clock.command(self.root, "worker", now=now + 60)
        clock.command(self.root, "dismiss", now=now + 60)
        os.environ["TZ"] = "EST5"
        self.uptime += 1
        state = clock.command(self.root, "worker", now=now + 61)
        self.assertEqual(state["alarm_due"], self.epoch(6, 12, 30))
        self.uptime += 5 * 3600 - 1
        state = clock.command(self.root, "worker", now=self.epoch(5, 12, 30))
        self.assertEqual(state["pending"], [])

    def test_timezone_change_while_stopped_skips_old_zone_deadline(self):
        now = self.epoch(5, 6, 0)
        clock.command(self.root, "set-alarm", "07:30", now=now)
        os.environ["TZ"] = "EST5"
        self.boot_id = "boot-b"
        self.uptime = 50
        state = clock.command(self.root, "worker", now=self.epoch(5, 8, 0))
        self.assertEqual(state["pending"], [])
        self.assertEqual(state["alarm_due"], self.epoch(5, 12, 30))

    def test_overdue_alarm_survives_same_boot_restart(self):
        now = self.epoch(5, 6, 0)
        clock.command(self.root, "set-alarm", "07:30", now=now)
        self.uptime += 2 * 3600
        state = clock.command(self.root, "worker", now=self.epoch(5, 8, 0))
        self.assertEqual(state["pending"], ["Daily alarm: 07:30"])
        self.assertEqual(state["alarm_due"], self.epoch(6, 7, 30))

    def test_overdue_alarm_survives_normal_reboot(self):
        now = self.epoch(5, 6, 0)
        clock.command(self.root, "set-alarm", "07:30", now=now)
        self.boot_id = "boot-b"
        self.uptime = 50
        state = clock.command(self.root, "worker", now=self.epoch(5, 8, 0))
        self.assertEqual(state["pending"], ["Daily alarm: 07:30"])
        self.assertEqual(state["alarm_due"], self.epoch(6, 7, 30))
        self.uptime += 1
        self.assertEqual(len(clock.command(self.root, "worker", now=self.epoch(5, 8, 0) + 1)["pending"]), 1)

    def test_pre_upgrade_overdue_alarm_is_preserved(self):
        self.root.mkdir(parents=True)
        (self.root / "clock-service.json").write_text(json.dumps({
            "alarm": "07:30", "alarm_due": self.epoch(5, 7, 30),
            "timer_due": None, "pending": [],
        }), encoding="utf-8")
        state = clock.command(self.root, "worker", now=self.epoch(5, 8, 0))
        self.assertEqual(state["pending"], ["Daily alarm: 07:30"])
        self.assertEqual(state["alarm_due"], self.epoch(6, 7, 30))

    def test_dst_gap_skipped_and_repeated_hour_only_fires_once(self):
        os.environ["TZ"] = "America/New_York"
        spring = calendar.timegm((2026, 3, 8, 6, 0, 0))
        clock.command(self.root, "set-alarm", "02:30", now=spring)
        self.assertEqual(clock.command(self.root, "status", now=spring)["alarm_due"],
                         calendar.timegm((2026, 3, 9, 6, 30, 0)))

        fall = calendar.timegm((2026, 11, 1, 5, 40, 0))
        clock.command(self.root, "set-alarm", "01:30", now=fall)
        self.assertEqual(clock.command(self.root, "status", now=fall)["alarm_due"],
                         calendar.timegm((2026, 11, 1, 6, 30, 0)))
        self.uptime += 50 * 60
        state = clock.command(self.root, "worker", now=fall + 50 * 60)
        self.assertEqual(state["pending"], ["Daily alarm: 01:30"])
        self.uptime += 1
        self.assertEqual(len(clock.command(self.root, "worker", now=fall + 50 * 60 + 1)["pending"]), 1)

        early_root = self.root / "early"
        self.uptime = 100
        early = calendar.timegm((2026, 11, 1, 5, 29, 0))
        clock.command(early_root, "set-alarm", "01:30", now=early)
        self.uptime += 60
        self.assertEqual(len(clock.command(early_root, "worker", now=early + 60)["pending"]), 1)
        self.uptime += 3600
        self.assertEqual(len(clock.command(early_root, "worker", now=early + 3660)["pending"]), 1)


if __name__ == "__main__":
    unittest.main()
