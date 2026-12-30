import os
from pathlib import Path
import signal
import subprocess
import sys
import tempfile
import threading
import time
import unittest

MODEM = Path(__file__).resolve().parents[1] / "os/oneplus12/modem"
ARM64 = b"\x7fELF\x02\x01\x01" + bytes(9) + b"\x03\x00\xb7\x00" + bytes(44)
X86 = ARM64.replace(b"\xb7\x00", b"\x3e\x00")
STORAGE = {"modem_fs1": "modemst1", "modem_fs2": "modemst2", "modem_fsg": "fsg",
           "modem_fsc": "fsc", "oem_stanvbk": "oplusstanvbk_a", "oem_dycnvbk": "oplusdycnvbk"}
# Stand-ins for the commands that would change this computer. $T is the test folder.
COMMANDS = {
    "blockdev": '''case $1 in
        --setro) [ -e "$T/no-setro" ] || touch "$2.readonly" ;;
        --getro) [ -e "$2.readonly" ] && echo 1 || echo 0 ;;
    esac''',
    "insmod": '''mkdir -p "$S/sys/module/ipanetm" "$S/sys/class/net/rmnet_ipa0"
        [ ! -e "$T/fault" ] || echo "BUG: something broke" >> "$S/dev/kmsg"''',
    "dmesg": 'if [ "${1:-}" = -W ]; then exec tail -n +1 -f "$T/crashes"; else cat "$S/dev/kmsg"; fi',
    "stdbuf": 'shift; exec "$@"',
    "pkill": 'kill -TERM "$(cat "$T/manager")" 2> /dev/null',
    "pgrep": 'kill -0 "$(cat "$T/manager")" 2> /dev/null',
    "udevadm": "", "sync": "",
    # With $T/kernel the modem's state reads as it does on the phone once the modem has stopped.
    "ip": '[ ! -e "$T/kernel" ] || [ "$2" != delete ] || echo offline > "$M/state"',
    # Like the real one, it does not start next to another.
    "ModemManager": '''! kill -0 "$(cat "$T/manager")" 2> /dev/null || exit 1
        echo $$ > "$T/manager"
        echo "$LD_PRELOAD" >> "$T/preloaded"
        exec env -u LD_PRELOAD sleep 60''',
}
HELPERS = {
    "rmtfs": '''[ ! -e "$T/no-rmtfs" ] || exit 1
        [ ! -e "$T/writes" ] || echo changed > "$S/dev/sda1"
        exec sleep 60''',
    "tqftpserv": "exec sleep 60",
    "ims-service": '''trap 'echo "ims-service ended with modem $(cat "$M/state")" >> "$T/calls"; exit' TERM
        until [ "$(cat "$M/state")" = start ]; do sleep 0.02; done
        [ -e "$T/silent" ] || echo "[1.0] ims: the modem is ready"
        while :; do sleep 0.05; done''',
    # $T/sim holds what it finds at each start of the modem, a line each: the result, then the
    # words. The last line stays.
    "sim-status": '''[ -s "$T/sim" ] || { echo "in use (ready)"; exit 0; }
        read -r result words < "$T/sim"
        [ "$(wc -l < "$T/sim")" -le 1 ] || sed -i 1d "$T/sim"
        [ "$result" != hang ] || exec sleep 60
        echo "$words"
        exit "$result"''',
}
LEFT_OUT = "2 there, but the modem has not taken it into use"
EVERYTHING = ["ims", "modem-manager", "modem-watch", "rmtfs", "tqftpserv"]


class StartModemTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        self.system = self.root / "system"
        for path in ("dev", "lib/firmware", "proc", "run", "var/log", "sys/class/uio/uio0"):
            (self.system / path).mkdir(parents=True)
        (self.system / "proc/bootconfig").write_text('androidboot.slot_suffix = "_a"\n')
        (self.system / "sys/class/uio/uio0/name").write_text("rmtfs\n")
        for name in ("dev/uio0", "dev/kmsg"):
            (self.system / name).touch()
        (self.root / "crashes").touch()
        for index, name in enumerate(["oplusstanvbk_b", *STORAGE.values()]):
            entry = self.system / f"sys/class/block/sda{index}"
            entry.mkdir(parents=True)
            (entry / "uevent").write_text(f"MAJOR=8\nPARTNAME={name}\n")
            (self.system / f"dev/sda{index}").write_text(f"contents of {name}")
        for index, name in enumerate(("6800000.remoteproc-adsp", "4080000.remoteproc-mss",
                                      "32300000.remoteproc-cdsp")):
            processor = self.system / f"sys/class/remoteproc/remoteproc{index}"
            processor.mkdir(parents=True)
            (processor / "name").write_text(name + "\n")
            (processor / "state").write_text("running\n")
            (processor / "recovery").write_text("disabled\n")
        self.modem = self.system / "sys/class/remoteproc/remoteproc1"
        (self.modem / "state").write_text("offline\n")
        for folder, programs in (("commands", COMMANDS), ("files/bin", HELPERS)):
            (self.root / folder).mkdir(parents=True)
            for name, body in programs.items():
                path = self.root / folder / name
                path.write_text(f'#!/bin/sh\necho "{name} $*" >> "$T/calls"\n{body}\n')
                path.chmod(0o755)
        self.addCleanup(self.end_everything)

    def end_everything(self):
        """Also ends helpers that a broken script has lost: without the stand-ins they would
        go on with this computer's own programs, such as its ModemManager."""
        mark, found = f"T={self.root}".encode(), True
        while found:
            found = False
            for process in Path("/proc").glob("[0-9]*"):
                try:
                    if mark in (process / "environ").read_bytes().split(b"\0"):
                        os.kill(int(process.name), signal.SIGKILL)
                        found = True
                except OSError:
                    pass

    def run_script(self, action="start"):
        return subprocess.run(
            ["sh", MODEM / "start-modem.sh", action], capture_output=True, text=True, timeout=20,
            env={**os.environ, "T": str(self.root), "S": str(self.system), "M": str(self.modem),
                 "TABULA_MODEM_SYSTEM": str(self.system), "TABULA_MODEM_SETTLE": "0.1",
                 "TABULA_MODEM_FILES": str(self.root / "files"), "TABULA_MODEM_WAIT": "10",
                 "TABULA_MODEM_PATH": f"{self.root / 'commands'}:"})

    def calls(self):
        path = self.root / "calls"
        return path.read_text().splitlines() if path.exists() else []

    def position(self, start):
        return next(i for i, line in enumerate(self.calls()) if line.startswith(start))

    def state(self):
        return (self.modem / "state").read_text().strip()

    def alive(self):
        found = []
        for path in (self.system / "run/tabula-modem").glob("*.pid"):
            try:
                os.killpg(int(path.read_text() or 0) or 2 ** 30, 0)
                found.append(path.stem)
            except ProcessLookupError:
                pass
        return sorted(found)

    def assert_never_started(self, result, message):
        self.assertIn(message, result.stderr)
        self.assertNotIn("start", self.state())
        self.assertNotIn("start", (self.system / "sys/class/remoteproc/remoteproc0/state").read_text())
        self.assertEqual(self.alive(), [])

    def test_starts_in_the_safe_order(self):
        result = self.run_script()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.state(), "start")
        self.assertEqual((self.modem / "recovery").read_text(), "enabled\n")
        self.wait_for_starts(1)
        # Every partition with the phone's identity is read-only before anything else runs.
        for link, name in STORAGE.items():
            device = (self.system / "run/tabula-modem/storage" / link).resolve()
            self.assertEqual(device.read_text(), f"contents of {name}")
            self.assertTrue(Path(f"{device}.readonly").exists(), name)
        calls = self.calls()
        self.assertTrue(all(line.startswith("blockdev") for line in calls[:12]))
        self.assertLess(self.position("udevadm control --reload"), self.position("insmod"))
        self.assertLess(self.position("insmod"), self.position("rmtfs"))
        self.assertLess(self.position("ims-service"), self.position("sim-status 10"))
        self.assertLess(self.position("sim-status 10"), self.position("ip link add modem-none"))
        self.assertLess(self.position("ip link add modem-none"), self.position("ModemManager"))
        self.assertEqual(self.alive(), EVERYTHING)
        self.assertEqual(self.said(result), ["starting the modem", "SIM: in use (ready)", "the modem runs"])
        # Nothing may ever switch the data path off and on.
        self.assertFalse([line for line in calls if "rmnet_ipa" in line])

    def test_the_storage_helper_never_writes(self):
        self.run_script()
        self.assertIn(f"rmtfs -r -o {self.system}/run/tabula-modem/storage", self.calls())

    def test_stop_ends_everything_else_and_checks_the_identity(self):
        self.run_script()
        self.wait_for_starts(1)
        result = self.run_script("stop")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("identity partitions are unchanged", result.stdout)
        self.assertEqual(self.state(), "stop")
        self.assertIn("ims-service ended with modem start", self.calls())
        self.assertIn("ip link delete modem-none", self.calls())
        self.assertEqual(self.alive(), ["modem-manager"])
        self.wait_for_starts(1)
        self.assertEqual(self.modem_starts(), 1)

    def test_a_changed_identity_is_reported(self):
        self.run_script()
        (self.system / "dev/sda1").write_text("changed")
        result = self.run_script("stop")
        self.assertEqual(result.returncode, 1)
        self.assertIn("WARNING: the phone's identity partitions changed", result.stderr)

    def test_does_not_start_when_storage_stays_writable(self):
        (self.root / "no-setro").touch()
        self.assert_never_started(self.run_script(), "could not write-protect modemst1")
        self.assertFalse([line for line in self.calls() if not line.startswith("blockdev")])

    def test_does_not_start_without_every_partition(self):
        (self.system / "sys/class/block/sda5/uevent").write_text("PARTNAME=other\n")
        self.assert_never_started(self.run_script(), "partition oplusstanvbk_a is missing")

    def test_does_not_start_after_a_driver_fault(self):
        (self.root / "fault").touch()
        result = self.run_script()
        self.assertEqual(result.returncode, 3)
        self.assert_never_started(result, "reported a fault after ipanetm.ko")

    def test_old_faults_do_not_count(self):
        (self.system / "dev/kmsg").write_text("Oops: from before\n")
        # The real /dev/kmsg keeps old lines, unlike this file.
        (self.root / "commands/dmesg").write_text(
            '#!/bin/sh\n[ "${1:-}" != -W ] || exec tail -f "$T/crashes"\n'
            'echo "Oops: from before"; cat "$S/dev/kmsg"\n')
        self.assertEqual(self.run_script().returncode, 0)

    def test_does_not_start_when_a_helper_ends(self):
        (self.root / "no-rmtfs").touch()
        self.assert_never_started(self.run_script(), "rmtfs ended; see tabula-rmtfs.log")

    def test_a_silent_modem_is_switched_off(self):
        (self.root / "silent").touch()
        result = self.run_script()
        self.assertEqual(result.returncode, 1)
        self.assert_never_started(result, "no sign of life")
        self.assertEqual(self.state(), "stop")

    def test_a_modem_that_keeps_crashing_is_switched_off(self):
        self.run_script()
        line = "qcom_q6v5_pas 4080000.remoteproc-mss: fatal error received: rf.c:549\n"
        with open(self.root / "crashes", "a") as log:
            log.write(line * 2 + "remoteproc-adsp: fatal error received\n")
        time.sleep(0.4)
        self.assertEqual(self.state(), "start")
        with open(self.root / "crashes", "a") as log:
            log.write(line)
        for _ in range(50):
            if self.state() == "stop":
                break
            time.sleep(0.1)
        self.assertEqual(self.state(), "stop")
        self.assertIn("three times in ten minutes",
                      (self.system / "var/log/tabula-modem-watch.log").read_text())

    def sim(self, *found):
        """What sim-status finds at each start of the modem. A stop then ends as it does on the phone."""
        (self.root / "sim").write_text("".join(f"{line}\n" for line in found))
        (self.root / "kernel").touch()

    @staticmethod
    def said(result):
        return [line.split("] tabula-modem: ", 1)[1] for line in result.stdout.splitlines()]

    def modem_starts(self):
        return len([line for line in self.calls() if line.startswith("rmtfs ")])

    def test_a_modem_that_left_the_sim_out_starts_once_more(self):
        self.sim(LEFT_OUT, "0 in use (ready)")
        result = self.run_script()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.said(result), [
            "starting the modem",
            "SIM: there, but the modem has not taken it into use",
            "the modem starts once more, because it left the SIM out",
            "stopped; the phone's identity partitions are unchanged",
            "starting the modem",
            "SIM: in use (ready)",
            "the modem runs"])
        self.assertEqual((self.state(), self.modem_starts()), ("start", 2))
        # ModemManager never saw the modem of the first start.
        self.wait_for_starts(1)
        self.assertEqual(self.alive(), EVERYTHING)
        # The first start ended in the order of every stop, and whole, before the second began.
        calls = self.calls()
        ended, gone = calls.index("ims-service ended with modem start"), calls.index("ip link delete modem-none")
        second = [at for at, line in enumerate(calls) if line.startswith("rmtfs ")][1]
        self.assertLess(ended, gone)
        self.assertLess(gone, second)
        for once in ("insmod", "ip link add modem-none"):
            self.assertEqual(len([line for line in calls if line.startswith(once)]), 1, once)
        self.assertFalse([line for line in calls if "rmnet_ipa" in line])

    def test_a_sim_that_stays_left_out_does_not_keep_the_modem_starting(self):
        self.sim(LEFT_OUT)
        result = self.run_script()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.said(result)[-3:], [
            "SIM: there, but the modem has not taken it into use",
            "the modem left the SIM out again, and stays as it is",
            "the modem runs"])
        self.assertEqual((self.state(), self.modem_starts()), ("start", 2))
        self.wait_for_starts(1)
        self.assertEqual(self.alive(), EVERYTHING)

    def assert_one_start(self, found, said):
        self.sim(found)
        result = self.run_script()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.said(result)[1:], [said, "the modem runs"])
        self.assertEqual((self.state(), self.modem_starts()), ("start", 1))
        self.wait_for_starts(1)
        self.assertEqual(self.alive(), EVERYTHING)

    def test_no_sim_is_no_reason_to_start_again(self):
        self.assert_one_start("0 none in the phone", "SIM: none in the phone")

    def test_a_modem_that_did_not_say_is_no_reason_to_start_again(self):
        self.assert_one_start("1 the modem did not say (it offers no SIM service)",
                              "SIM: the modem did not say (it offers no SIM service)")

    def test_a_question_without_an_end_is_ended(self):
        self.assert_one_start("hang", "SIM: no answer (124)")

    def test_a_missing_question_is_no_reason_to_start_again(self):
        (self.root / "files/bin/sim-status").unlink()
        result = self.run_script()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("No such file", self.said(result)[1])
        self.assertEqual((self.state(), self.modem_starts()), ("start", 1))
        self.wait_for_starts(1)

    def test_does_not_start_again_when_the_identity_changed(self):
        (self.root / "writes").touch()
        self.sim(LEFT_OUT)
        result = self.run_script()
        self.assertEqual(result.returncode, 1)
        self.assertIn("WARNING: the phone's identity partitions changed", result.stderr)
        self.assertEqual((self.state(), self.modem_starts(), self.starts()), ("offline", 1, 0))
        self.assertEqual(self.alive(), [])

    def test_does_not_start_again_while_the_modem_has_not_stopped(self):
        self.sim(LEFT_OUT)
        (self.root / "kernel").unlink()
        result = self.run_script()
        self.assertEqual(result.returncode, 1)
        self.assertIn("the modem already runs", result.stderr)
        self.assertEqual((self.modem_starts(), self.starts()), (1, 0))

    def starts(self):
        return len([line for line in self.calls() if line.startswith("ModemManager")])

    def wait_for_starts(self, times):
        for _ in range(100):
            if self.starts() >= times:
                break
            time.sleep(0.1)
        time.sleep(0.2)
        self.assertEqual(self.starts(), times)
        os.kill(int((self.root / "manager").read_text()), 0)

    def test_modem_manager_starts_again_when_it_ends(self):
        self.run_script()
        self.wait_for_starts(1)
        for times in (2, 3):
            os.kill(int((self.root / "manager").read_text()), signal.SIGABRT)
            self.wait_for_starts(times)
        log = (self.system / "var/log/tabula-modem-manager.log").read_text()
        self.assertEqual(log.count("ModemManager ended (134)"), 2)
        library = f"{self.root}/files/lib/call-states.so\n"
        self.assertEqual((self.root / "preloaded").read_text(), library * 3)

    def test_there_is_only_one_modem_manager(self):
        # D-Bus can start one too. That one lacks the library, and takes a while to end.
        other = subprocess.Popen(["sh", "-c", "trap 'sleep 0.4; exit 7' TERM; while :; do sleep 0.1; done"])
        self.addCleanup(other.wait)
        self.addCleanup(other.kill)
        (self.root / "manager").write_text(str(other.pid))
        threading.Thread(target=other.wait, daemon=True).start()
        self.run_script()
        self.wait_for_starts(1)
        self.assertEqual(other.returncode, 7)
        first = int((self.root / "manager").read_text())
        self.run_script("stop")
        (self.modem / "state").write_text("offline\n")
        self.assertEqual(self.run_script().returncode, 0)
        self.wait_for_starts(2)
        self.assertRaises(ProcessLookupError, os.kill, first, 0)
        time.sleep(1.2)
        self.wait_for_starts(2)

    def test_modem_manager_starts_again_when_the_modem_is_back(self):
        def write(*lines):
            with open(self.system / "var/log/tabula-ims.log", "a") as log:
                log.write("".join(f"[2.0] ims: {line}\n" for line in lines))

        connected = "the data path to the modem is ready", "calling system: registered"
        self.run_script()
        write(*connected)
        time.sleep(0.4)
        self.wait_for_starts(1)
        watch = self.system / "var/log/tabula-modem-watch.log"
        self.assertNotIn("the modem is back", watch.read_text())
        for times in (2, 3):
            write("the modem stopped; its connections are gone", "the modem is ready", *connected)
            self.wait_for_starts(times)
        time.sleep(1)
        self.assertEqual(watch.read_text().count("the modem is back"), 2)
        self.run_script("stop")
        self.assertEqual(self.alive(), ["modem-manager"])

    def test_starts_again_after_a_stop(self):
        self.run_script()
        self.run_script("stop")
        # As the kernel does: the data path is gone until the modem runs again.
        (self.modem / "state").write_text("offline\n")
        (self.system / "sys/class/net/rmnet_ipa0").rmdir()
        result = self.run_script()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.state(), "start")
        self.assertEqual(len([line for line in self.calls() if line.startswith("insmod")]), 1)

    def test_needs_the_data_path(self):
        (self.root / "commands/insmod").write_text("#!/bin/sh\n")
        self.assert_never_started(self.run_script(), "the data path did not appear")

    def test_a_second_start_changes_nothing(self):
        self.run_script()
        self.wait_for_starts(1)
        before = self.calls()
        result = self.run_script()
        self.assertEqual((result.returncode, self.calls()), (1, before))
        self.assertIn("already runs", result.stderr)


class InstallModemTests(unittest.TestCase):
    FILES = "bin/rmtfs", "bin/tqftpserv", "bin/data-path", "lib/call-states.so", "modules/ipanetm.ko"

    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.bundle, self.target = Path(temporary.name, "bundle"), Path(temporary.name, "root")
        for name in self.FILES:
            path = self.bundle / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(ARM64)

    def install(self):
        return subprocess.run(["sh", MODEM / "install-modem.sh", self.target, self.bundle],
                              capture_output=True, text=True)

    def test_installs_everything(self):
        result = self.install()
        self.assertEqual(result.returncode, 0, result.stderr)
        files = self.target / "usr/local/lib/tabula-modem"
        for name in ("rmtfs", "tqftpserv", "data-path", "ims-service", "sim-status", "start-modem"):
            self.assertEqual((files / "bin" / name).stat().st_mode & 0o777, 0o755)
        # The programs find their modules next to them. They have no other place to look.
        for program, part, module in (("ims-service", "MobileData", "mobile_data"),
                                      ("sim-status", "Client", "qmi")):
            found = subprocess.run(
                [sys.executable, "-c", "import runpy, sys; sys.path[0] = sys.argv[1]; "
                 "print(runpy.run_path(sys.argv[1] + '/' + sys.argv[2])[sys.argv[3]].__module__)",
                 files / "bin", program, part], cwd="/", capture_output=True, text=True)
            self.assertEqual((found.stdout, found.stderr), (module + "\n", ""))
        for name in ("modules/ipanetm.ko", "lib/call-states.so"):
            self.assertEqual((files / name).stat().st_mode & 0o777, 0o644)
        rules = (self.target / "etc/udev/rules.d/85-tabula-modem.rules").read_text()
        real = next(line for line in rules.splitlines() if '"rmnet_ipa*"' in line)
        self.assertIn('ENV{NM_UNMANAGED}="1"', real)
        self.assertIn('ENV{ID_MM_CANDIDATE}="0"', real)

    def test_a_bad_bundle_changes_nothing(self):
        for name in self.FILES:
            for content in (b"", X86):
                with self.subTest(name=name, content=content[:4]):
                    (self.bundle / name).write_bytes(content)
                    result = self.install()
                    self.assertEqual(result.returncode, 1)
                    self.assertIn(name, result.stderr)
                    self.assertFalse(self.target.exists())
                    (self.bundle / name).write_bytes(ARM64)


if __name__ == "__main__":
    unittest.main()
