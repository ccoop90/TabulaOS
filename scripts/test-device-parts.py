"""The phone's graphics chip, Bluetooth, sensors, NFC and USB drives: their programs, with stand-ins for the devices."""
import importlib.util
import json
import math
import os
from pathlib import Path
import socket
import struct
import subprocess
import sys
import tempfile
import time
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[1]
PHONE = ROOT / "os/oneplus12"
ARM64 = b"\x7fELF\x02\x01\x01" + bytes(9) + b"\x03\x00\xb7\x00" + bytes(44)


def program(path):
    sys.path.insert(0, str((PHONE / path).parent))
    spec = importlib.util.spec_from_file_location(Path(path).stem.replace("-", "_"), PHONE / path)
    module = importlib.util.module_from_spec(spec)
    sys.dont_write_bytecode = True
    spec.loader.exec_module(module)
    return module


bluetooth = program("bluetooth/bluetooth-chip.py")
sensors = program("sensors/sensor-service.py")
nfc = program("nfc/nfc-service.py")
link = sensors.sensor_link


class Folder(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.folder = Path(temporary.name)

    def put(self, name, contents="", mode=None):
        path = self.folder / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(contents if isinstance(contents, bytes) else contents.encode())
        if mode:
            path.chmod(mode)
        return path


class BluetoothTests(unittest.TestCase):
    def test_packets_are_cut_out_of_the_stream(self):
        command = bytes([1, 3, 12, 0])
        data = bytes([2, 1, 0, 2, 0, 9, 9])
        self.assertEqual(bluetooth.take_packet(command + data), command)
        self.assertEqual(bluetooth.take_packet(data), data)
        self.assertIsNone(bluetooth.take_packet(data[:-1]))
        self.assertIsNone(bluetooth.take_packet(data[:2]))
        with self.assertRaises(bluetooth.Problem):
            bluetooth.take_packet(b"\x77")

    def test_the_chip_is_woken_before_a_packet_and_may_sleep_afterwards(self):
        relay = bluetooth.Relay()
        command = bytes([1, 3, 12, 0])
        relay.linux_says(command)
        self.assertAlmostEqual(relay.turn(10.0), 10.1)
        self.assertEqual(relay.to_chip, bluetooth.WAKE)
        relay.turn(10.05)
        self.assertEqual(relay.to_chip, bluetooth.WAKE, "asked again too soon")
        relay.turn(10.2)
        self.assertEqual(relay.to_chip, bluetooth.WAKE * 2)
        relay.to_chip.clear()
        relay.chip_says(bluetooth.AWAKE)
        self.assertAlmostEqual(relay.turn(10.3), 12.3)
        self.assertEqual(relay.to_chip, command)
        relay.to_chip.clear()
        self.assertIsNone(relay.turn(12.4))
        self.assertEqual(relay.to_chip, bluetooth.SLEEP)

    def test_only_packets_reach_linux(self):
        relay = bluetooth.Relay()
        event = bytes([4, 0x0E, 2, 1, 1])
        relay.chip_says(bluetooth.WAKE + event[:3])
        self.assertEqual((bytes(relay.to_chip), bytes(relay.to_linux)), (bluetooth.AWAKE, b""))
        relay.chip_says(event[3:] + bluetooth.SLEEP)
        self.assertEqual(bytes(relay.to_linux), event)

    def test_the_settings_get_the_address_and_the_speed(self):
        def entry(tag, data):
            return struct.pack("<HHQ", tag, len(data), 0) + data

        body = entry(2, bytes(6)) + entry(9, b"keep") + entry(17, b"\x01\x00\x07")
        settings = struct.pack("<I", 2 | len(body) << 8) + body
        address = bytes.fromhex("021122334455")
        changed = bluetooth.adapt(settings, address)
        self.assertIn(address[::-1], changed)
        self.assertIn(b"keep", changed)
        self.assertTrue(changed.endswith(bytes([0x81, bluetooth.SPEED_CODE, 7])))
        with self.assertRaises(bluetooth.Problem):
            bluetooth.adapt(struct.pack("<I", 2 | 16 << 8) + entry(9, b"1234"), address)

    def test_the_address_is_made_from_the_one_of_the_wifi(self):
        self.assertEqual(bluetooth.own_address("x=1\nIntf0MacAddress=001122334455\n").hex(), "021122334455")
        with self.assertRaises(bluetooth.Problem):
            bluetooth.own_address("END")
        self.assertEqual(bluetooth.firmware_names(0x200, 0)[0], "hmtbtfw20.tlv")


def reading(*values):
    return link.field(1, struct.pack(f"<{len(values)}f", *values)) + link.field(2, 3)


class FakeSensors:
    def __init__(self):
        self.ids, self.did, self.news = {}, [], []
        self.ours, self.theirs = socket.socketpair()

    def fileno(self):
        return self.ours.fileno()

    def find(self, kind, seconds=3):
        if kind == "gone":
            return None
        self.ids[kind] = kind
        return kind

    def stream(self, kind, rate):
        self.did.append(("stream", kind))

    def follow(self, kind):
        self.did.append(("follow", kind))

    def stop(self, kind):
        self.did.append(("stop", kind))

    def say(self, *event):
        self.news.append(event)
        self.theirs.send(b".")

    def receive(self):
        self.ours.recv(100)
        news, self.news = self.news, []
        return news


class SensorTests(Folder):
    def setUp(self):
        super().setUp()
        self.put("light/max_brightness", "4000")
        self.brightness = self.put("light/brightness", "1400\n")
        self.put("touch")
        for name, value in (("FOLDER", self.folder / "run"), ("STATE", self.folder / "state"), ("BACKLIGHT", self.folder / "light"),
                            ("TOUCH", str(self.folder / "touch"))):
            patcher = patch.object(sensors, name, value)
            patcher.start()
            self.addCleanup(patcher.stop)
        grabbed = patch.object(sensors.fcntl, "ioctl", lambda *_: 0)
        grabbed.start()
        self.addCleanup(grabbed.stop)
        quiet = patch.object(sensors, "say", lambda *_: None)
        quiet.start()
        self.addCleanup(quiet.stop)
        (self.folder / "run").mkdir()
        self.sensors = FakeSensors()
        self.service = sensors.Service(self.sensors, sensors.Screen())
        for one in (self.sensors.ours, self.sensors.theirs, self.service.door):
            self.addCleanup(one.close)

    def level(self):
        return int(self.brightness.read_text())

    def client(self, word):
        client = socket.socket(socket.AF_UNIX)
        self.addCleanup(client.close)
        client.settimeout(2)
        client.connect(str(self.folder / "run/link"))
        client.sendall(word.encode() + b"\n")
        self.service.turn()
        self.service.turn()
        return client

    def test_messages_of_the_sensor_processor(self):
        self.assertEqual(list(link.fields(link.field(3, 300) + link.field(1, b"ab"))), [(3, 300), (1, b"ab")])
        for broken in (b"\x08", b"\x0a\x05a", b"\x80" * 12):
            with self.assertRaises((ValueError, IndexError)):
                list(link.fields(broken))
        self.assertIn(link.sensor_id((1, 2)), link.request((1, 2), 513, b"x"))

    def test_heading_flat_and_upright(self):
        def turned(degrees, upright=False):
            """A quaternion for a phone that points there: turned around the vertical, and maybe put up before."""
            half = math.radians(-degrees) / 2
            z = (0, 0, math.sin(half), math.cos(half))
            x = (math.sin(math.pi / 4), 0, 0, math.cos(math.pi / 4)) if upright else (0, 0, 0, 1)
            return (z[3] * x[0] - z[2] * x[1], z[3] * x[1] + z[2] * x[0], z[2] * x[3] + z[3] * x[2], z[3] * x[3] - z[2] * x[2])

        for degrees in (0, 45, 90, 180, 300):
            for upright in (False, True):
                off = (sensors.heading(turned(degrees, upright)) - degrees + 180) % 360 - 180
                self.assertAlmostEqual(off, 0, places=5, msg=f"{degrees} {upright}")

    def test_more_light_is_brighter(self):
        levels = [sensors.brightness_for(lux) for lux in (0, 3, 50, 120, 900, 30000)]
        self.assertEqual(levels, sorted(levels))
        self.assertEqual((levels[0], levels[-1]), (.03, 1))

    def test_a_sensor_runs_only_while_somebody_asks(self):
        client = self.client("heading")
        self.assertEqual(self.sensors.did, [("stream", "rotv")])
        self.sensors.say("rotv", link.READING, reading(0, 0, 0, 1, 3))
        self.service.turn()
        self.assertEqual(client.recv(100), b"heading 0.0\n")
        client.close()
        self.service.turn()
        self.assertEqual(self.sensors.did[-1], ("stop", "rotv"))

    def test_the_screen_is_dark_at_the_ear_and_comes_back(self):
        client = self.client("ear")
        self.sensors.say("proximity", link.NEARNESS, link.field(1, 1))
        self.service.turn()
        self.assertEqual((self.level(), client.recv(100)), (0, b"near\n"))
        self.sensors.say("proximity", link.NEARNESS, link.field(1, 0))
        self.service.turn()
        self.assertEqual(self.level(), 1400)
        self.sensors.say("proximity", link.NEARNESS, link.field(1, 1))
        self.service.turn()
        self.assertEqual(self.level(), 0)
        client.close()  # The call is over.
        self.service.turn()
        self.assertEqual(self.level(), 1400)

    def test_a_dark_screen_is_lit_again_after_a_crash(self):
        self.client("ear")
        self.sensors.say("proximity", link.NEARNESS, link.field(1, 1))
        self.service.turn()
        self.assertEqual(self.level(), 0)
        sensors.Screen()
        self.assertEqual(self.level(), 1400)

    def test_a_screen_that_is_off_stays_off(self):
        self.brightness.write_text("0\n")
        self.client("ear")
        for near in (1, 0):
            self.sensors.say("proximity", link.NEARNESS, link.field(1, near))
            self.service.turn()
            self.assertEqual(self.level(), 0)

    def light(self, lux, times=5, up=2.0):
        for _ in range(times):
            self.sensors.say("accel", link.READING, reading(0, 9, up))
            self.sensors.say("ambient_light_rear", link.READING, reading(lux, 0, 1))
            self.service.turn()
        for _ in range(200):
            self.service.screen.step()

    def test_brightness_follows_the_light_and_the_taste_of_the_user(self):
        self.assertEqual(self.client("automatic on").recv(100), b"automatic on\n")
        self.light(20000)
        self.assertEqual(self.level(), 4000)
        self.light(200)
        self.assertEqual(self.level(), 1400)
        self.light(0, up=9.8)  # It lies on the sensor.
        self.assertEqual(self.level(), 1400)
        self.brightness.write_text("700\n")  # with the slider
        self.light(200)
        self.assertEqual(self.level(), 700)
        self.light(20000)
        self.assertEqual(self.level(), 2000)
        self.brightness.write_text("0\n")  # the power button
        self.light(20000)
        self.assertEqual(self.level(), 0)
        self.assertEqual(self.sensors.did[-2:], [("stop", "ambient_light_rear"), ("stop", "accel")])
        self.assertEqual(self.client("automatic off").recv(100), b"automatic off\n")

    def test_a_sensor_that_is_not_there_yet_is_looked_for_again(self):
        with patch.object(self.sensors, "find", lambda *_: None):
            self.client("light")
        self.assertEqual(self.sensors.did, [])
        self.service.again.clear()
        self.service.arrange()
        self.assertEqual(self.sensors.did[0], ("stream", "ambient_light_rear"))


def record(kind, contents, name=1, flags=0xC0):
    return bytes([flags | 0x10 | name, len(kind), len(contents)]) + kind + contents


class FakeTag:
    """Answers as a tag of type 2, from its memory, or as a card of type 4, from its files."""

    def __init__(self, memory=None, message=None):
        self.memory, self.message = memory, message
        self.asked = []

    def exchange(self, data):
        self.asked.append(data)
        if self.memory is not None:
            at = data[1] * 4
            return (self.memory + bytes(64))[at:at + 16] + b"\x00"
        if data[1] == 0xA4:
            self.file = data[5:7]
            return b"\x90\x00"
        file = bytes.fromhex("000F20003B00340406E10400FF00FF") if self.file == b"\xe1\x03" else len(self.message).to_bytes(2, "big") + self.message
        at = int.from_bytes(data[2:4], "big")
        return file[at:at + data[4]] + b"\x90\x00"


class NfcTests(Folder):
    def test_what_tags_say(self):
        self.assertEqual(nfc.meaning(record(b"U", b"\x04example.org/a")), {"kind": "link", "content": "https://example.org/a"})
        self.assertEqual(nfc.meaning(record(b"T", b"\x02enHello")), {"kind": "text", "content": "Hello"})
        poster = record(b"T", b"\x02enSee", flags=0x80) + record(b"U", b"\x03example.org", flags=0x40)
        self.assertEqual(nfc.meaning(record(b"Sp", poster))["content"], "See")
        self.assertEqual(nfc.meaning(record(b"image/png", b"x", name=2))["kind"], "other")
        self.assertEqual(nfc.meaning(record(b"U", b"\x00file:///home/a"))["kind"], "text")
        for broken in (b"", b"\xd1\x01", b"\xd1\x01\xffU", b"\xff" * 30):
            self.assertEqual(nfc.meaning(broken)["kind"], "other")
        self.assertEqual(nfc.meaning(record(b"U", b"\x04a.org/\xe2\x80\xae\nx"))["content"], "https://a.org/x")

    def test_a_tag_of_type_2_is_read_as_far_as_needed(self):
        message = record(b"U", b"\x04example.org/" + b"a" * 60)
        memory = bytes(12) + bytes([0xE1, 0x10, 0x3E, 0]) + bytes([1, 3, 0xA0, 0x0C, 0x34]) + bytes([3, len(message)]) + message + b"\xfe"
        tag = FakeTag(memory=memory)
        self.assertEqual(nfc.read_type_2(tag), message)
        self.assertLess(len(tag.asked), 8)
        with self.assertRaises(nfc.Problem):
            nfc.read_type_2(FakeTag(memory=bytes(64)))

    def test_a_card_of_type_4(self):
        message = record(b"T", b"\x02en" + b"x" * 200)
        self.assertEqual(nfc.read_type_4(FakeTag(message=message)), message)

    def test_the_service_searches_only_when_wanted_and_lit(self):
        light = self.put("brightness", "100")

        class Chip:
            def __init__(self):
                self.did, self.news = [], []
                self.wake, self.woken = os.pipe()

            def __getattr__(self, name):
                return lambda *values: self.did.append(name)

            def receive(self, _seconds):
                return None

        chip = Chip()
        self.addCleanup(os.close, chip.wake)
        self.addCleanup(os.close, chip.woken)
        with patch.object(nfc, "FOLDER", self.folder / "run"), patch.object(nfc, "STATE", self.folder / "state"), \
                patch.object(nfc, "BACKLIGHT", light):
            service = nfc.Service(chip)
            self.addCleanup(service.door.close)
            service.arrange()
            self.assertEqual(chip.did, [])
            client = socket.socket(socket.AF_UNIX)
            self.addCleanup(client.close)
            client.connect(str(self.folder / "run/link"))
            client.sendall(b"on\n")
            service.turn()
            service.turn()
            service.arrange()
            self.assertEqual(chip.did, ["start", "search"])
            lines = client.recv(1000).decode().splitlines()
            self.assertEqual([json.loads(line) for line in lines], [{"on": False}, {"on": True}])
            light.write_text("0")
            service.arrange()
            self.assertEqual(chip.did[2:], ["rest"])
            chip.did.clear()
            with patch.object(nfc, "read_type_2", lambda _chip: record(b"U", b"\x04a.org")), patch.object(nfc.time, "sleep", lambda _: None):
                found = bytes([0x61, 5, 4, 1, 1, 2, 7])
                service.packet(found)
                service.packet(found)  # It still lies there.
            self.assertEqual(json.loads(client.recv(1000)), {"tag": {"kind": "link", "content": "https://a.org"}})


class ScriptTests(Folder):
    """The scripts that start the parts, and the one for drives, in a folder in place of the phone."""

    def setUp(self):
        super().setUp()
        self.calls = self.put("calls")
        for name in ("mount", "umount", "sync", "insmod", "chgrp", "pkexec", "setsid", "bluetoothctl"):
            self.stand_in(name)
        self.stand_in("pgrep", "exit 1")

    def stand_in(self, name, body="exit 0"):
        self.put(f"bin/{name}", f'#!/bin/sh\necho "{name} $*" >> "{self.calls}"\n{body}\n', 0o755)

    def run_script(self, script, *arguments, left_running=0, **environment):
        self.calls.write_text("")
        result = subprocess.run(["sh", PHONE / script, *map(str, arguments)], capture_output=True, text=True, timeout=30,
                                env={"PATH": f"{self.folder}/bin:/usr/bin:/bin", "TABULA_USER": os.environ.get("USER", "root"), **environment})
        for _ in range(100):  # What the script left running writes its line as well.
            if self.calls.read_text().count("setsid") >= left_running:
                break
            time.sleep(.02)
        self.called = self.calls.read_text().replace(str(self.folder), "")
        return result

    def graphics(self, *arguments):
        return self.run_script("graphics/start-graphics.sh", *arguments, TABULA_GRAPHICS_SYSTEM=str(self.folder),
                               TABULA_GRAPHICS_ROOT=f"{self.folder}/lib")

    def test_the_graphics_chip_is_left_out_after_a_crash(self):
        self.put("lib/firmware/a.fw", "firmware")
        self.put("dev/kgsl-3d0")
        self.put("dev/dma_heap/system")
        (self.folder / "vendor/firmware").mkdir(parents=True)
        note = self.folder / "var/lib/tabula-graphics/starting"
        self.assertEqual(self.graphics().returncode, 0)
        self.assertIn("insmod /lib/modules/msm_kgsl.ko", self.called)
        self.assertEqual((self.folder / "vendor/firmware/a.fw").read_text(), "firmware")
        self.assertTrue(note.exists())
        # The phone crashed before the desktop had settled.
        self.assertEqual(self.graphics().returncode, 1)
        self.assertNotIn("insmod", self.called)
        self.assertEqual(self.graphics().returncode, 0)
        self.graphics("settled")
        self.assertFalse(note.exists())
        self.assertEqual(self.graphics().returncode, 0)

    def test_a_driver_that_does_not_load_is_no_crash(self):
        self.stand_in("insmod", "exit 1")
        (self.folder / "lib/firmware").mkdir(parents=True)
        self.assertEqual(self.graphics().returncode, 1)
        self.assertFalse((self.folder / "var/lib/tabula-graphics/starting").exists())

    def drive(self, *arguments, kind="vfat", label="My Stick/../x"):
        # The script looks for the real programs first, so that udev needs no path.
        text = (PHONE / "drives/usb-drive.sh").read_text().replace("PATH=/usr/sbin", f"PATH={self.folder}/bin:/usr/sbin")
        script = self.put("usb-drive", text)
        return self.run_script(script, *arguments, TABULA_DRIVES_SYSTEM=str(self.folder), ID_FS_TYPE=kind, ID_FS_LABEL=label)

    def test_only_drives_on_usb_are_opened(self):
        for name, place in (("sda1", "platform/soc/ufshc/host0/block/sda/sda1"), ("sdz1", "platform/a600000.dwc3/xhci/usb1/1-1/host1/block/sdz/sdz1")):
            (self.folder / "sys/devices" / place).mkdir(parents=True)
            (self.folder / "sys/class/block").mkdir(parents=True, exist_ok=True)
            (self.folder / "sys/class/block" / name).symlink_to(self.folder / "sys/devices" / place)
        mounts = self.put("proc/mounts", "/dev/loop0 / ext4 rw 0 0\n")
        self.assertNotEqual(self.drive("add", "sda1").returncode, 0)
        self.assertNotEqual(self.drive("add", "../sdz1").returncode, 0)
        self.assertEqual(self.called, "")
        self.assertEqual(self.drive("add", "sdz1").returncode, 0)
        self.assertIn("mount -t vfat -o nosuid,nodev,noexec,uid=", self.called)
        self.assertIn("/dev/sdz1 /media/My_Stick_.._x", self.called)
        content = self.put("media/My_Stick_.._x/file")
        self.assertNotEqual(self.drive("add", "sdz1", kind="crypto_LUKS").returncode, 0)
        self.assertEqual([one.name for one in (self.folder / "media").iterdir()], ["My_Stick_.._x"])
        content.unlink()
        folder = self.folder / "media/My_Stick_.._x"
        mounts.write_text(f"/dev/loop0 / ext4 rw 0 0\n/dev/sdz1 {folder} vfat rw 0 0\n/dev/sda1 /home ext4 rw 0 0\n")
        for other in ("/home", "/", f"{self.folder}/media/none"):
            self.assertNotEqual(self.drive("eject", other).returncode, 0)
            self.assertNotIn("umount", self.called)
        self.assertEqual(self.drive("eject", folder).returncode, 0)
        self.assertIn("umount /media/My_Stick_.._x", self.called)
        self.assertFalse(folder.exists())
        folder.mkdir()
        self.assertEqual(self.drive("remove", "sdz1").returncode, 0)
        self.assertIn("umount -l /media/My_Stick_.._x", self.called)

    def test_the_sensors_get_the_settings_of_the_factory_once(self):
        self.put("sys/class/block/sda2/uevent", "PARTNAME=persist\n")
        self.stand_in("mount", f'mkdir -p "{self.folder}/run/tabula-persist/sensors/registry/registry"')
        self.put("dev/adsprpc-smd-secure")
        here = {"TABULA_SENSORS_SYSTEM": str(self.folder), "TABULA_SENSORS_ROOT": "/lib/sensors", "TABULA_AUDIO_ROOT": "/lib/audio"}
        self.assertEqual(self.run_script("sensors/start-sensors.sh", left_running=2, **here).returncode, 0)
        self.assertIn("mount -t ext4 -o ro,noload /dev/sda2 /run/tabula-persist", self.called)
        self.assertIn("insmod /lib/audio/modules/frpc-adsprpc.ko", self.called)
        self.assertEqual(os.readlink(self.folder / "vendor/etc/sensors"), "/lib/sensors/vendor/sensors")
        self.assertEqual(self.run_script("sensors/start-sensors.sh", left_running=2, **here).returncode, 0)
        self.assertNotIn("mount", self.called)

    def test_bluetooth_is_switched_on_only_if_it_was_on(self):
        self.put("sys/class/block/sdd1/uevent", "PARTNAME=bluetooth_a\n")
        self.put("proc/bootconfig", 'androidboot.slot_suffix = "_a"\n')
        self.put("lib/modules/order", "bluetooth.ko\nhci_uart.ko\n")
        (self.folder / "sys/module/bluetooth").mkdir(parents=True)
        (self.folder / "sys/class/bluetooth/hci0").mkdir(parents=True)
        here = {"TABULA_BLUETOOTH_SYSTEM": str(self.folder), "TABULA_BLUETOOTH_ROOT": f"{self.folder}/lib", "TABULA_USER": "mobile"}
        self.assertEqual(self.run_script("bluetooth/start-bluetooth.sh", **here).returncode, 0)
        self.assertIn("mount -t vfat -o ro,shortname=lower /dev/sdd1", self.called)
        self.assertEqual(self.called.count("insmod"), 1)
        self.assertNotIn("bluetoothctl", self.called)
        self.put("home/mobile/.local/share/mobile-os-shell/bluetooth-on")
        self.run_script("bluetooth/start-bluetooth.sh", **here)
        self.assertIn("bluetoothctl power on", self.called)


class InstallTests(Folder):
    FILES = ["graphics/modules/msm_kgsl.ko", *(f"graphics/lib/{name}" for name in (
        "libEGL_mesa.so.0", "libgbm.so.1", "libvulkan_freedreno.so", "gbm/dri_gbm.so", "libgallium-1.so")),
        *(f"graphics/firmware/{name}" for name in ("gmu_gen70900.bin", "gen70900_sqe.fw", "gen70900_aqe.fw", "gen70900_zap.mbn")),
        "graphics/share/glvnd/egl_vendor.d/50_mesa.json", "graphics/share/vulkan/icd.d/freedreno_icd.json",
        *(f"bluetooth/modules/{name}.ko" for name in ("bluetooth", "btbcm", "btqca", "hci_uart", "rfcomm", "hidp")),
        "sensors/vendor/sensors/a.json", "sensors/odm/sensor/b.json", "nfc/modules/nxp-nci.ko"]

    def setUp(self):
        super().setUp()
        for name in self.FILES:
            self.put(f"bundle/{name}", ARM64)

    def install(self):
        return subprocess.run(["sh", PHONE / "install-devices.sh", self.folder / "root", self.folder / "bundle"],
                              capture_output=True, text=True)

    def test_everything_gets_its_place_and_the_shell_finds_its_mesa(self):
        self.assertEqual(self.install().returncode, 0)
        library = self.folder / "root/usr/local/lib"
        for name in self.FILES:
            self.assertTrue((library / f"tabula-{name}").is_file(), name)
        for name in ("graphics/bin/start-graphics", "bluetooth/bin/start-bluetooth", "sensors/bin/start-sensors", "nfc/bin/start-nfc"):
            self.assertEqual((library / f"tabula-{name}").stat().st_mode & 0o777, 0o755)
        shell = (ROOT / "src/graphics.rs").read_text()
        for name in ("share/glvnd/egl_vendor.d/50_mesa.json", "share/vulkan/icd.d/freedreno_icd.json"):
            self.assertIn(name, shell)

    def test_a_bad_bundle_changes_nothing(self):
        for name in ("nfc/modules/nxp-nci.ko", "graphics/lib/libEGL_mesa.so.0"):
            self.put(f"bundle/{name}", b"no program")
            self.assertNotEqual(self.install().returncode, 0)
            self.assertFalse((self.folder / "root").exists())
            self.put(f"bundle/{name}", ARM64)

    def test_a_part_may_be_missing(self):
        (self.folder / "bundle/nfc/modules/nxp-nci.ko").unlink()
        (self.folder / "bundle/nfc/modules").rmdir()
        (self.folder / "bundle/nfc").rmdir()
        self.assertEqual(self.install().returncode, 0)
        self.assertFalse((self.folder / "root/usr/local/lib/tabula-nfc").exists())


if __name__ == "__main__":
    unittest.main()
