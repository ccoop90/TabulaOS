import math
import os
from pathlib import Path
import signal
import socket
import stat
import subprocess
import tempfile
import time
import unittest

SOURCES = Path(__file__).resolve().parents[1] / "os/oneplus12/audio"
# Only what the program uses of the phone's audio library (AGM) and of tinyalsa.
AGM = """
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
enum direction { RX = 1, TX };
enum agm_media_format { AGM_FORMAT_PCM_S16_LE = 2, AGM_FORMAT_PCM_S24_LE, AGM_FORMAT_PCM_S32_LE = 5 };
enum { AGM_DATA_FORMAT_FIXED_POINT = 1 };
enum agm_data_mode { AGM_DATA_BLOCKING = 1 };
enum agm_session_mode { AGM_SESSION_DEFAULT, AGM_SESSION_NO_HOST };
struct agm_media_config { uint32_t rate, channels; enum agm_media_format format; uint32_t data_format; };
struct agm_session_config { enum direction dir; enum agm_session_mode sess_mode;
                            uint32_t start_threshold; enum agm_data_mode data_mode; };
struct agm_buffer_config { uint32_t count; size_t size; };
struct aif_info { char aif_name[64]; enum direction dir; };
int agm_init(void);
int agm_deinit(void);
int agm_get_aif_info_list(struct aif_info *, size_t *);
int agm_aif_set_media_config(uint32_t, struct agm_media_config *);
int agm_aif_set_metadata(uint32_t, uint32_t, uint8_t *);
int agm_session_set_metadata(uint32_t, uint32_t, uint8_t *);
int agm_session_aif_connect(uint32_t, uint32_t, bool);
int agm_session_aif_get_tag_module_info(uint32_t, uint32_t, void *, size_t *);
int agm_session_aif_set_params(uint32_t, uint32_t, void *, size_t);
int agm_session_open(uint32_t, enum agm_session_mode, uint64_t *);
int agm_session_set_config(uint64_t, struct agm_session_config *, struct agm_media_config *,
                           struct agm_buffer_config *);
int agm_session_prepare(uint64_t);
int agm_session_start(uint64_t);
int agm_session_stop(uint64_t);
int agm_session_close(uint64_t);
int agm_session_read(uint64_t, void *, size_t *);
int agm_session_write(uint64_t, void *, size_t *);
"""
TINYALSA = """
struct mixer;
struct mixer_ctl;
enum mixer_ctl_type { MIXER_CTL_TYPE_INT = 1, MIXER_CTL_TYPE_ENUM };
struct mixer *mixer_open(unsigned int);
void mixer_close(struct mixer *);
struct mixer_ctl *mixer_get_ctl_by_name(struct mixer *, const char *);
enum mixer_ctl_type mixer_ctl_get_type(const struct mixer_ctl *);
int mixer_ctl_set_enum_by_string(struct mixer_ctl *, const char *);
int mixer_ctl_set_value(struct mixer_ctl *, unsigned int, int);
"""
# Stands in for both libraries. It writes each step to the file "log", and fails at the
# steps that the file "fail" lists. What is read is a 1 in every byte, then a 2, and so on.
LIBRARY = r"""
#include <fcntl.h>
#include <stdarg.h>
#include <stdio.h>
#include <string.h>
#include <unistd.h>
#include <agm/agm_api.h>
#include <tinyalsa/asoundlib.h>
#define TAGS 6
static int step(const char *format, ...) {
    char text[400], fail[1000] = "";
    va_list list;
    va_start(list, format);
    vsnprintf(text, sizeof(text) - 1, format, list);
    va_end(list);
    int file = open("fail", O_RDONLY);
    if (file >= 0) {
        if (read(file, fail, sizeof(fail) - 1) < 0) fail[0] = 0;
        close(file);
    }
    strcat(text, "\n");
    int bad = strstr(fail, text) != NULL;
    file = open("log", O_WRONLY | O_CREAT | O_APPEND, 0600);
    if (write(file, text, strlen(text)) < 0) bad = 1;
    close(file);
    return bad ? -22 : 0;
}
static int keys(const char *what, uint32_t id, uint8_t *data) {
    char text[300] = "";
    uint32_t *at = (uint32_t *)data;
    for (int part = 0; part < 2; part++) {
        if (part) strcat(text, " /");
        for (uint32_t n = *at++; n; n--, at += 2) sprintf(text + strlen(text), " %x=%x", at[0], at[1]);
    }
    return step("%s %u%s", what, id, text);
}
int agm_init(void) { return 0; }
int agm_deinit(void) { return step("end"); }
int agm_get_aif_info_list(struct aif_info *list, size_t *count) {
    static const char *names[] = {"MI2S-LPAIF-TX-SECONDARY", "MI2S-LPAIF-RX-SECONDARY", "CODEC_DMA-LPAIF_RXTX-TX-3"};
    for (int i = 0; list && i < 3; i++) strcpy(list[i].aif_name, names[i]);
    *count = 3;
    return 0;
}
int agm_aif_set_media_config(uint32_t link, struct agm_media_config *m) {
    return step("format %u %u %u %d", link, m->rate, m->channels, m->format);
}
int agm_aif_set_metadata(uint32_t link, uint32_t size, uint8_t *data) { (void)size; return keys("link", link, data); }
int agm_session_set_metadata(uint32_t id, uint32_t size, uint8_t *data) { (void)size; return keys("sound", id, data); }
int agm_session_aif_connect(uint32_t id, uint32_t link, bool on) { return step("%s %u %u", on ? "connect" : "disconnect", id, link); }
int agm_session_aif_get_tag_module_info(uint32_t id, uint32_t link, void *list, size_t *size) {
    static const uint32_t tags[TAGS] = {0xc0000007, 0xc000000b, 0xc0000011, 0xc0000019, 0xc000003a, 0xc000010a};
    uint32_t *at = list;
    (void)link;
    *size = 4 + TAGS * 16;
    for (int i = 0; at && i < TAGS; i++) {
        if (!i) *at++ = TAGS;
        *at++ = tags[i], *at++ = 1, *at++ = 0x1700b911, *at++ = id * 0x1000 + (tags[i] & 0xfff);
    }
    return 0;
}
int agm_session_aif_set_params(uint32_t id, uint32_t link, void *data, size_t size) {
    uint32_t *at = data;
    char text[200] = "";
    (void)link;
    if (size % 8 || size != ((16 + at[2] + 7) & ~7u)) return step("bad size %zu", size);
    for (uint32_t i = 0; i < (at[2] + 3) / 4; i++) sprintf(text + strlen(text), " %x", at[4 + i]);
    return at[0] < 0x1000 ? step("set %u module %x: %x%s", id, at[0], at[1], text)
                          : step("set %u tag %x: %x%s", id, at[0] & 0xfff, at[1], text);
}
int agm_session_open(uint32_t id, enum agm_session_mode mode, uint64_t *handle) {
    int bad = step("open %u%s", id, mode == AGM_SESSION_NO_HOST ? "" : " for this program");
    *handle = bad ? 0 : id;
    return bad;
}
int agm_session_set_config(uint64_t id, struct agm_session_config *c, struct agm_media_config *m, struct agm_buffer_config *b) {
    return step("setup %lu %s format %d, %u buffers of %zu, from %u", (unsigned long)id, c->dir == RX ? "out" : "in",
                m->format, b->count, b->size, c->start_threshold);
}
int agm_session_prepare(uint64_t id) { return step("prepare %lu", (unsigned long)id); }
int agm_session_start(uint64_t id) { return step("start %lu", (unsigned long)id); }
int agm_session_stop(uint64_t id) { return step("stop %lu", (unsigned long)id); }
int agm_session_close(uint64_t id) { return step("close %lu", (unsigned long)id); }
int agm_session_read(uint64_t id, void *data, size_t *size) {
    static unsigned char count;
    memset(data, ++count, *size);
    usleep(20000);
    return step("read %lu", (unsigned long)id);
}
int agm_session_write(uint64_t id, void *data, size_t *size) {
    int file = open("sound", O_WRONLY | O_CREAT | O_APPEND, 0600);
    int bad = write(file, data, *size) < 0;
    close(file);
    usleep(5000);
    return bad | step("write %lu %d", (unsigned long)id, *(uint8_t *)data);
}
struct mixer *mixer_open(unsigned int card) { return (struct mixer *)(uintptr_t)(card + 1); }
void mixer_close(struct mixer *mixer) { (void)mixer; }
struct mixer_ctl *mixer_get_ctl_by_name(struct mixer *mixer, const char *name) { (void)mixer; return (struct mixer_ctl *)name; }
enum mixer_ctl_type mixer_ctl_get_type(const struct mixer_ctl *control) {
    const char *name = (const char *)control;
    return strstr(name, " MUX") || strstr(name, " MODE") || strstr(name, "ChMap") || strstr(name, "Profile")
               ? MIXER_CTL_TYPE_ENUM : MIXER_CTL_TYPE_INT;
}
int mixer_ctl_set_enum_by_string(struct mixer_ctl *control, const char *value) { return step("%s = %s", (const char *)control, value); }
int mixer_ctl_set_value(struct mixer_ctl *control, unsigned int id, int value) { (void)id; return step("%s = %d", (const char *)control, value); }
"""
FRAME = 3840  # 20 ms of sound
PACKET_NS = 20_000_000
PLAYER, SENSE, HEAR, TALK, RECORD = 100, 101, 102, 103, 104
FEEDBACK_LINK, AMPLIFIERS, MICROPHONES = 0, 1, 2


class SoundTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        temporary = tempfile.TemporaryDirectory()
        cls.addClassCleanup(temporary.cleanup)
        cls.built = Path(temporary.name)
        for name, text in (("agm/agm_api.h", AGM), ("tinyalsa/asoundlib.h", TINYALSA),
                           ("library.c", LIBRARY)):
            (cls.built / name).parent.mkdir(exist_ok=True)
            (cls.built / name).write_text(text)
        subprocess.run(["cc", "-O2", "-Wall", "-Wextra", "-Werror", "-I", cls.built, "-o",
                        cls.built / "tabula-speaker", SOURCES / "speaker.c", SOURCES / "call.c",
                        SOURCES / "record.c", cls.built / "library.c", "-lm", "-lpthread"],
                       check=True)

    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)

    def steps(self):
        log = self.root / "log"
        return log.read_text().splitlines() if log.exists() else []

    def fresh(self):
        """The steps since the last time."""
        steps = self.steps()
        new, self.seen = steps[getattr(self, "seen", 0):], len(steps)
        return new

    def wait_for(self, step, times=1):
        for _ in range(300):
            if self.steps().count(step) >= times:
                return
            time.sleep(0.01)
        self.fail(f"no {step!r} in {self.steps()[-30:]}")

    def fail_at(self, *steps):
        (self.root / "fail").write_text("".join(f"{step}\n" for step in steps))

    def serve(self):
        os.mkfifo(self.root / "speaker", 0o600)
        with open(self.root / "errors", "w") as errors:
            self.program = subprocess.Popen(
                [self.built / "tabula-speaker", "--fifo", "speaker", "--calls", "call",
                 "--microphone", "microphone"], cwd=self.root, stderr=errors)
        self.addCleanup(self.program.wait)
        self.addCleanup(self.program.kill)
        self.pipe = os.open(self.root / "speaker", os.O_RDWR | os.O_NONBLOCK)
        self.addCleanup(os.close, self.pipe)
        for _ in range(300):
            if (self.root / "microphone").exists():
                break
            time.sleep(0.01)
        self.fresh()

    def connect(self, name="call"):
        link = socket.socket(socket.AF_UNIX, socket.SOCK_SEQPACKET)
        self.addCleanup(link.close)
        link.settimeout(5)
        for _ in range(100):
            try:
                link.connect(str(self.root / name))
                break
            except ConnectionRefusedError:
                time.sleep(0.01)
        return link

    def ask(self, link, text):
        link.send(text.encode())
        return link.recv(64).decode()

    def play(self, value, frames=1):
        os.write(self.pipe, bytes([value]) * int(FRAME * frames))

    def busy(self):
        """The processor time the program has used, in seconds."""
        times = Path(f"/proc/{self.program.pid}/stat").read_text().rpartition(")")[2].split()[11:13]
        return sum(map(int, times)) / os.sysconf("SC_CLK_TCK")

    def assert_switches_are_back(self, on, off):
        """Every switch that was set is at what it is at on the phone while nobody listens."""
        changed = {step.split(" = ")[0] for step in on if " = " in step}
        rest = dict(step.split(" = ") for step in off if " = " in step)
        self.assertEqual(set(rest), changed)
        for name, value in rest.items():
            if "TFA" not in name and name not in ("ADC1 MUX", "ADC4 MUX"):
                self.assertIn(value, ("0", "ZERO", "MSM_DMIC", "ADC_INVALID"), name)

    def in_order(self, steps, *expected):
        places = []
        for step in expected:
            self.assertIn(step, steps)
            places.append(steps.index(step))
        self.assertEqual(places, sorted(places), [steps[place] for place in places])

    # Calls

    def test_a_call_on_the_earpiece(self):
        self.serve()
        call = self.connect()
        self.assertEqual(self.ask(call, "earpiece"), "ok")
        steps = self.fresh()
        self.in_order(
            steps, "TFA_CHIP_SELECTOR = 1", "TFA Profile = receiver", "TX DEC0 MUX = SWR_MIC",
            f"link {AMPLIFIERS} a2000000=a2000004 ac000000=ac000005 /",
            f"sound {HEAR} a1000000=a1000010 b3000000=b3000001 af000000=af000001 /",
            f"open {HEAR}", f"open {TALK}", f"set {HEAR} module 4: 80011bc 11c05000",
            f"start {HEAR}", f"start {TALK}")
        self.assertIn(f"link {MICROPHONES} a3000000=a3000004 ad000000=ad000009 /", steps)
        self.assertIn(f"sound {TALK} b1000000=b1000007 b3000000=b3000001 /", steps)
        self.assertIn(f"format {AMPLIFIERS} 48000 2 3", steps)
        self.assertIn(f"format {MICROPHONES} 48000 2 2", steps)
        for tag in ("11", "19"):
            self.in_order(steps, f"open {HEAR}", f"set {HEAR} tag {tag}: 8001024 bb80 20018 20001",
                          f"start {HEAR}")
        self.in_order(steps, f"open {TALK}", f"set {TALK} module 4: 8001310 11c05000 2",
                      f"set {TALK} tag 7: 8001036 0", f"start {TALK}")
        self.in_order(steps, "TX SMIC MUX0 = SWR_MIC4", "TX SMIC MUX1 = SWR_MIC9", f"open {TALK}")
        self.assertFalse([step for step in steps if str(SENSE) in step or "tag 10a" in step])
        self.assertIn("earpiece", (self.root / "errors").read_text())

    def test_everything_is_off_after_a_call(self):
        self.serve()
        call = self.connect()
        self.ask(call, "earpiece")
        on = self.fresh()
        call.close()
        self.wait_for("TX SMIC MUX1 = ZERO")
        off = self.fresh()
        self.in_order(off, f"set {HEAR} tag 3a: 800134f 1", f"stop {HEAR}", f"stop {TALK}",
                      f"close {HEAR}", f"close {TALK}", "TFA_CHIP_SELECTOR = 3",
                      "TFA Profile = speaker")
        self.assert_switches_are_back(on, off)

    def test_the_loudspeakers_are_protected_in_a_call(self):
        self.serve()
        self.assertEqual(self.ask(self.connect(), "speaker"), "ok")
        steps = self.fresh()
        self.in_order(
            steps, "TFA_CHIP_SELECTOR = 3", "TFA Profile = speaker", f"open {HEAR}",
            f"set {HEAR} tag 10a: 1800b921 6058100 60000 0", f"start {HEAR}", f"start {SENSE}",
            f"start {TALK}")
        self.assertIn(f"link {AMPLIFIERS} a2000000=a2000001 ac000000=ac000005 / ef000000=0", steps)
        self.assertIn(f"link {MICROPHONES} a3000000=a3000001 ad000000=ad000009 /", steps)
        self.in_order(steps, "TX SMIC MUX0 = SWR_MIC9", "TX SMIC MUX1 = SWR_MIC4")

    def test_no_loud_call_without_protection(self):
        self.serve()
        for step in (f"set {HEAR} tag 10a: 1800b921 6058100 60000 0", f"open {SENSE}",
                     f"start {SENSE}"):
            with self.subTest(step=step):
                self.fail_at(step)
                call = self.connect()
                self.assertEqual(self.ask(call, "speaker"), "failed")
                steps = self.fresh()
                self.assertEqual(steps.count(f"open {HEAR}"), 1)
                self.in_order(steps, step, f"close {HEAR}", f"close {TALK}")
                self.assertNotIn(f"start {TALK}", steps)
                self.assertEqual(f"stop {HEAR}" in steps, f"start {HEAR}" in steps)
                call.close()
                self.assertEqual(self.ask(self.connect(), "louder"), "no call")

    def test_muting(self):
        self.serve()
        call = self.connect()
        self.assertEqual(self.ask(call, "earpiece muted"), "ok")
        self.in_order(self.fresh(), f"set {TALK} tag 7: 8001036 1", f"start {TALK}")
        self.assertEqual(self.ask(call, "earpiece"), "ok")
        self.assertEqual(self.fresh(), [f"set {TALK} tag 7: 8001036 0"])
        self.fail_at(f"set {TALK} tag 7: 8001036 1")
        self.assertEqual(self.ask(call, "earpiece muted"), "failed")
        self.assertEqual(self.ask(call, "earpiece"), "ok")

    def test_changing_between_earpiece_and_loudspeakers(self):
        self.serve()
        call = self.connect()
        self.ask(call, "earpiece")
        self.fresh()
        self.assertEqual(self.ask(call, "speaker muted"), "ok")
        steps = self.fresh()
        self.in_order(steps, f"close {TALK}", f"open {HEAR}", f"set {TALK} tag 7: 8001036 1",
                      f"start {TALK}")
        self.assertEqual(self.ask(call, "earpiece"), "ok")
        self.in_order(self.fresh(), f"close {SENSE}", f"stop {HEAR}", f"open {HEAR}")
        self.fail_at(f"open {SENSE}")
        self.assertEqual(self.ask(call, "speaker"), "failed")
        self.assertEqual(self.fresh()[-1], "TX SMIC MUX1 = ZERO")
        self.assertEqual(self.ask(call, "earpiece"), "ok")
        self.in_order(self.fresh(), "TFA_CHIP_SELECTOR = 1", f"start {TALK}")

    def test_a_failure_leaves_nothing_open(self):
        self.serve()
        for step in ("TFA Profile = receiver", "ADC4 ChMap = SWRM_TX3_CH2", f"open {HEAR}",
                     f"open {TALK}", f"set {HEAR} module 4: 80011bc 11c05000", f"start {HEAR}",
                     f"prepare {TALK}", f"start {TALK}"):
            with self.subTest(step=step):
                self.fail_at(step)
                call = self.connect()
                self.assertEqual(self.ask(call, "earpiece"), "failed")
                steps = self.fresh()
                self.assertIn(step, steps)
                for session in (HEAR, TALK):
                    opened = f"open {session}" in steps and step != f"open {session}"
                    self.assertEqual(steps.count(f"close {session}"), int(opened))
                self.assertEqual(steps[-1], "TX SMIC MUX1 = ZERO")
                (self.root / "fail").unlink()
                self.assertEqual(self.ask(call, "earpiece"), "ok")
                ended = self.steps().count("TX SMIC MUX1 = ZERO")
                call.close()
                self.wait_for("TX SMIC MUX1 = ZERO", ended + 1)
                self.fresh()

    def test_volume(self):
        self.serve()
        self.assertEqual(self.ask(self.connect(), "louder"), "no call")
        self.assertEqual(self.fresh(), [])
        call = self.connect()
        self.ask(call, "earpiece")
        self.assertIn(f"set {HEAR} module 4: 800116b 11c05000 3 8001166 3 80011b6 0 8001167 0",
                      self.fresh())
        self.assertEqual([self.ask(self.connect(), "louder") for _ in range(4)],
                         ["77", "88", "100", "100"])
        self.assertEqual(self.fresh()[-1],
                         f"set {HEAR} module 4: 800116b 11c05000 3 8001166 0 80011b6 0 8001167 0")
        self.assertEqual([self.ask(self.connect(), "quieter") for _ in range(10)][-2:], ["0", "0"])
        # The next call is as loud as this one was.
        self.ask(self.connect(), "louder")
        call.close()
        self.fresh()
        self.ask(self.connect(), "earpiece")
        self.assertIn(f"set {HEAR} module 4: 800116b 11c05000 3 8001166 8 80011b6 0 8001167 0",
                      self.fresh())

    def test_the_call_service_can_start_again_during_a_call(self):
        self.serve()
        first, second = self.connect(), self.connect()
        self.ask(first, "earpiece")
        self.fresh()
        self.assertEqual(self.ask(second, "earpiece"), "ok")
        self.assertEqual(first.recv(64), b"")
        first.close()
        time.sleep(0.1)
        self.assertEqual(self.fresh(), [f"set {TALK} tag 7: 8001036 0"])
        second.close()
        self.wait_for(f"close {TALK}")

    def test_other_words_are_refused(self):
        self.serve()
        call = self.connect()
        self.ask(call, "earpiece")
        for text in ("record", "earpiece ", "x" * 200):
            other = self.connect()
            other.send(text.encode())
            self.assertEqual(other.recv(64), b"")
        # One that says nothing does not hold up the others for long.
        self.connect()
        self.assertEqual(self.ask(call, "earpiece"), "ok")
        call.send(b"record")
        self.wait_for(f"close {TALK}")

    def test_only_the_phone_user_can_use_calls_and_the_microphones(self):
        self.serve()
        for name in ("call", "microphone"):
            found = (self.root / name).stat()
            self.assertTrue(stat.S_ISSOCK(found.st_mode))
            self.assertEqual(found.st_mode & 0o777, 0o600)
            self.assertEqual(found.st_uid, (self.root / "speaker").stat().st_uid)

    def test_ending_the_program_ends_the_call(self):
        self.serve()
        self.assertEqual(self.ask(self.connect(), "speaker"), "ok")
        self.ring()
        self.fresh()
        self.program.send_signal(signal.SIGTERM)
        self.assertEqual(self.program.wait(5), 0)
        self.in_order(self.fresh(), f"close {PLAYER}", f"close {SENSE}", f"close {HEAR}",
                      f"close {TALK}", "TX SMIC MUX1 = ZERO", "end")

    # The ringing tone

    def ring(self):
        ringer, before = self.connect(), self.steps().count(f"start {PLAYER}")
        ringer.send(b"ringing")
        self.wait_for(f"start {PLAYER}", before + 1)
        return ringer

    def sound(self, seconds):
        """What was played, as samples of the left side. The right side has to be the same."""
        size, played = int(seconds * 48000) * 4, self.root / "sound"
        for _ in range(600):
            if played.exists() and played.stat().st_size >= size:
                break
            time.sleep(0.01)
        samples = memoryview(played.read_bytes()[:size]).cast("h")
        self.assertEqual(len(samples), size // 2)
        self.assertEqual(samples[::2].tolist(), samples[1::2].tolist())
        return samples[::2].tolist()

    @staticmethod
    def strength(samples, hertz):
        """How much of a frequency is in the samples, as a part of full strength."""
        turns = [2 * math.pi * hertz * at / 48000 for at in range(len(samples))]
        return 2 / len(samples) / 32767 * math.hypot(
            sum(sample * math.sin(turn) for sample, turn in zip(samples, turns)),
            sum(sample * math.cos(turn) for sample, turn in zip(samples, turns)))

    def test_the_ringing_tone(self):
        self.serve()
        call = self.connect()
        self.ask(call, "earpiece")
        for _ in range(3):
            self.ask(self.connect(), "louder")
        self.fresh()
        self.ring()
        self.wait_for(f"start {PLAYER}")
        samples = self.sound(6.5)
        steps = self.fresh()
        self.in_order(
            steps, f"link {AMPLIFIERS} a2000000=a2000004 ac000000=ac000002 /",
            f"sound {PLAYER} a1000000=a1000001 ab000000=1 / a4000000=0",
            f"open {PLAYER} for this program", f"set {PLAYER} tag 19: 8001024 bb80 20018 20001",
            f"start {PLAYER}")
        self.assertEqual(steps.count(f"start {PLAYER}"), 1)
        self.assertFalse([step for step in steps if step.startswith((f"open {SENSE}", f"stop {HEAR}"))
                          or "tag 10a" in step])
        # A second of the tone, its rest, and the start of the next one.
        tone = samples[24000:72000]
        for hertz in (440, 480):
            self.assertAlmostEqual(20 * math.log10(self.strength(tone, hertz)), -22, delta=0.1)
        for hertz in (400, 460, 880):
            self.assertLess(self.strength(tone, hertz), 0.001)
        self.assertFalse(any(samples[2 * 48000:6 * 48000]))
        self.assertGreater(max(samples[6 * 48000:]), 2000)
        # It neither begins nor ends with a click.
        largest = max(abs(one - other) for one, other in zip(samples, samples[1:]))
        self.assertLess(largest, 5200 * 2 * math.pi * 480 / 48000)

    def test_the_ringing_tone_follows_the_volume_of_the_call(self):
        self.serve()
        self.ask(self.connect(), "earpiece")
        self.ring()
        before = max(self.sound(0.5))
        self.assertEqual(self.ask(self.connect(), "louder"), "77")
        self.ask(self.connect(), "louder")
        (self.root / "sound").unlink()
        self.assertAlmostEqual(20 * math.log10(max(self.sound(0.3)) / before), 6, delta=0.5)

    def test_the_ringing_tone_ends_with_its_connection(self):
        self.serve()
        call = self.connect()
        self.ask(call, "earpiece")
        ringer = self.ring()
        self.sound(0.2)
        ringer.close()
        self.wait_for(f"close {PLAYER}")
        self.fresh()
        busy = self.busy()
        time.sleep(0.3)
        self.assertLess(self.busy() - busy, 0.1)
        self.assertEqual(self.fresh(), [])
        # The next tone starts at the beginning again.
        (self.root / "sound").unlink()
        ringer = self.ring()
        samples = self.sound(2.5)
        self.assertTrue(any(samples[int(1.9 * 48000):2 * 48000]))
        self.assertFalse(any(samples[2 * 48000:]))
        ringer.close()
        self.wait_for(f"close {PLAYER}")
        # The call goes on, and ends without a click although the tone used its link.
        self.assertEqual(self.ask(call, "earpiece muted"), "ok")
        call.close()
        self.wait_for("TX SMIC MUX1 = ZERO")
        self.in_order(self.fresh(), f"set {HEAR} tag 3a: 800134f 1", f"stop {HEAR}")

    def test_the_ringing_tone_goes_where_the_call_goes(self):
        self.serve()
        call = self.connect()
        self.ask(call, "speaker")
        self.fresh()
        ringer = self.ring()
        steps = self.fresh()
        # The call protects the loudspeakers already, and goes on doing so.
        self.assertIn(f"link {AMPLIFIERS} a2000000=a2000001 ac000000=ac000002 / ef000000=0", steps)
        self.assertFalse([step for step in steps if "tag 10a" in step or f" {SENSE}" in step])
        self.assertEqual(self.ask(call, "earpiece"), "ok")
        self.wait_for(f"start {PLAYER}", 2)
        self.in_order(self.fresh(), f"close {PLAYER}", f"close {SENSE}", f"stop {HEAR}",
                      f"start {HEAR}", f"start {TALK}",
                      f"link {AMPLIFIERS} a2000000=a2000004 ac000000=ac000002 /", f"start {PLAYER}")
        self.assertEqual(self.ask(call, "speaker"), "ok")
        self.wait_for(f"start {PLAYER}", 3)
        self.fresh()
        ringer.close()
        self.wait_for(f"close {PLAYER}", 3)
        self.assertNotIn(f"close {SENSE}", self.fresh())

    def test_no_ringing_tone_without_a_call(self):
        self.serve()
        ringer = self.connect()
        ringer.send(b"ringing")
        time.sleep(0.1)
        self.assertEqual(self.fresh(), [])
        call = self.connect()
        self.ask(call, "earpiece")
        self.wait_for(f"start {PLAYER}")
        call.close()
        self.wait_for("TX SMIC MUX1 = ZERO")
        self.in_order(self.fresh(), f"start {HEAR}", f"start {PLAYER}", f"close {PLAYER}",
                      f"stop {HEAR}", f"close {TALK}")
        time.sleep(0.1)
        self.assertEqual(self.fresh(), [])

    def test_a_call_goes_on_when_the_ringing_tone_fails(self):
        self.serve()
        for step in (f"open {PLAYER} for this program", f"start {PLAYER}"):
            with self.subTest(step=step):
                (self.root / "fail").unlink(missing_ok=True)
                call = self.connect()
                self.ask(call, "earpiece")
                self.fail_at(step)
                ringer = self.connect()
                ringer.send(b"ringing")
                self.assertEqual(ringer.recv(64), b"")
                self.assertEqual(self.steps().count(step), 1)
                self.assertEqual(self.ask(call, "earpiece"), "ok")
                call.close()
                self.wait_for("TX SMIC MUX1 = ZERO")

    def test_music_comes_back_after_a_ringing_tone(self):
        self.serve()
        call = self.connect()
        self.ask(call, "earpiece")
        self.ring()
        call.close()
        self.wait_for("TX SMIC MUX1 = ZERO")
        self.fresh()
        self.play(3)
        self.wait_for(f"write {PLAYER} 3")
        self.in_order(
            self.fresh(), f"link {AMPLIFIERS} a2000000=a2000001 ac000000=ac000002 / ef000000=0",
            f"set {PLAYER} tag 10a: 1800b921 6058100 60000 0", f"start {PLAYER}", f"start {SENSE}",
            f"write {PLAYER} 3")

    # Recordings

    @staticmethod
    def packet(link):
        """The time of a packet's first sample in nanoseconds, and its sound."""
        data = link.recv(8192)
        return int.from_bytes(data[:8], "little"), data[8:]

    def off(self, times=1):
        """Waits until the microphones have been switched off this often."""
        self.wait_for("TX SMIC MUX1 = ZERO", times)

    def test_a_recording_gets_the_microphones(self):
        self.serve()
        before = time.monotonic_ns()
        listener = self.connect("microphone")
        (first, sound), (second, more) = self.packet(listener), self.packet(listener)
        after = time.monotonic_ns()
        self.assertEqual((sound, more), (bytes([1]) * FRAME, bytes([2]) * FRAME))
        # The times count the samples, and say when the first of a packet was heard.
        self.assertEqual(second - first, PACKET_NS)
        self.assertLessEqual(before, first)
        self.assertLessEqual(first + 2 * PACKET_NS, after)
        steps = self.fresh()
        self.in_order(
            steps, "TX DEC0 MUX = SWR_MIC", "TX SMIC MUX0 = SWR_MIC9", "TX SMIC MUX1 = SWR_MIC4",
            f"format {MICROPHONES} 48000 2 2", f"link {MICROPHONES} a3000000=a3000001 /",
            f"sound {RECORD} b1000000=b1000001 ab000000=1 / a4000000=0",
            f"connect {RECORD} {MICROPHONES}", f"open {RECORD} for this program",
            f"setup {RECORD} in format 2, 4 buffers of {FRAME}, from 1",
            f"set {RECORD} tag b: 8001024 bb80 20010 20001", f"prepare {RECORD}",
            f"start {RECORD}", f"read {RECORD}")
        # Only the microphones: the amplifiers stay as they are, and nothing else opens.
        self.assertFalse([step for step in steps if "TFA" in step])
        self.assertEqual([step for step in steps if step.startswith("open")],
                         [f"open {RECORD} for this program"])
        self.assertIn("microphones are on", (self.root / "errors").read_text())

    def test_the_microphones_go_off_with_the_connection(self):
        self.serve()
        listener = self.connect("microphone")
        self.packet(listener)
        on = self.fresh()
        listener.close()
        self.off()
        off = self.fresh()
        self.in_order(off, f"stop {RECORD}", f"close {RECORD}",
                      f"disconnect {RECORD} {MICROPHONES}", "TX_AIF1_CAP Mixer DEC0 = 0")
        self.assertEqual(off[-1], "TX SMIC MUX1 = ZERO")
        self.assert_switches_are_back(on, off)
        # Nothing reads them any more.
        time.sleep(0.1)
        self.assertEqual(self.fresh(), [])
        self.assertIn("microphones are off", (self.root / "errors").read_text())

    def test_a_listener_that_says_something_loses_the_microphones(self):
        self.serve()
        listener = self.connect("microphone")
        self.packet(listener)
        listener.send(b"louder")
        self.off()
        self.assertIn(f"close {RECORD}", self.steps())

    def test_one_listener_at_a_time(self):
        self.serve()
        first = self.connect("microphone")
        self.packet(first)
        self.assertEqual(self.connect("microphone").recv(8192), b"")
        self.assertEqual(len(self.packet(first)[1]), FRAME)
        self.assertEqual(self.steps().count(f"open {RECORD} for this program"), 1)

    def test_the_next_recording_can_begin_at_once(self):
        self.serve()
        first = self.connect("microphone")
        self.packet(first)
        self.fresh()
        # The program finds both at the same moment: the end of one and the next.
        self.program.send_signal(signal.SIGSTOP)
        first.close()
        second = self.connect("microphone")
        self.program.send_signal(signal.SIGCONT)
        began, sound = self.packet(second)
        self.assertEqual(len(sound), FRAME)
        self.in_order(self.fresh(), f"close {RECORD}", "TX SMIC MUX1 = ZERO",
                      "TX SMIC MUX1 = SWR_MIC4", f"open {RECORD} for this program")
        # Its times begin with its own sound.
        self.assertEqual(self.packet(second)[0], began + PACKET_NS)
        self.assertGreater(began, time.monotonic_ns() - 10**9)

    def test_a_call_takes_the_microphones_from_a_recording(self):
        self.serve()
        listener = self.connect("microphone")
        self.packet(listener)
        self.fresh()
        call = self.connect()
        self.assertEqual(self.ask(call, "speaker"), "ok")
        self.in_order(self.fresh(), f"stop {RECORD}", f"close {RECORD}", "TX SMIC MUX1 = ZERO",
                      "TFA_CHIP_SELECTOR = 3", f"open {HEAR}", f"open {TALK}", f"start {TALK}")
        # The listener gets what was on its way, and then the end.
        while listener.recv(8192):
            pass
        # None begins during the call.
        self.assertEqual(self.connect("microphone").recv(8192), b"")
        self.assertEqual(self.fresh(), [])
        call.close()
        self.off(2)
        self.assertEqual(len(self.packet(self.connect("microphone"))[1]), FRAME)

    def test_a_recording_that_cannot_begin_leaves_nothing_on(self):
        self.serve()
        opening = f"open {RECORD} for this program"
        for step in ("ADC4 ChMap = SWRM_TX3_CH2", f"link {MICROPHONES} a3000000=a3000001 /",
                     opening, f"setup {RECORD} in format 2, 4 buffers of {FRAME}, from 1",
                     f"set {RECORD} tag b: 8001024 bb80 20010 20001", f"prepare {RECORD}",
                     f"start {RECORD}", f"read {RECORD}"):
            with self.subTest(step=step):
                ended = self.steps().count("TX SMIC MUX1 = ZERO")
                self.fail_at(step)
                self.assertEqual(self.connect("microphone").recv(8192), b"")
                self.off(ended + 1)
                steps = self.fresh()
                self.assertIn(step, steps)
                self.assertEqual(steps.count(f"close {RECORD}"),
                                 int(opening in steps and step != opening))
                self.assertEqual(steps[-1], "TX SMIC MUX1 = ZERO")
                (self.root / "fail").unlink()
                again = self.connect("microphone")
                self.assertEqual(len(self.packet(again)[1]), FRAME)
                again.close()
                self.off(ended + 2)
                self.fresh()

    def test_a_listener_that_falls_behind_sees_what_it_lost(self):
        self.serve()
        listener = self.connect("microphone")
        times = [self.packet(listener)[0]]
        # Three seconds are more than waits for a listener.
        self.wait_for(f"read {RECORD}", 150)
        # The program has gone on serving the others.
        self.assertEqual(self.ask(self.connect(), "louder"), "no call")
        listener.setblocking(False)
        with self.assertRaises(BlockingIOError):
            while True:
                times.append(self.packet(listener)[0])
        listener.settimeout(5)
        times.append(self.packet(listener)[0])
        steps = [after - before for before, after in zip(times, times[1:])]
        # It has the oldest sound without a hole, and then the newest.
        self.assertGreater(len(steps), 20)
        self.assertEqual(steps.count(PACKET_NS), len(steps) - 1, steps)
        self.assertGreater(max(steps), 20 * PACKET_NS)
        self.assertEqual(max(steps) % PACKET_NS, 0)
        self.assertGreaterEqual(times[-1] - times[0], 149 * PACKET_NS)

    def test_music_plays_on_beside_a_recording(self):
        self.serve()
        self.play(1, 2)
        self.wait_for(f"write {PLAYER} 1", 2)
        self.fresh()
        listener = self.connect("microphone")
        self.assertEqual(len(self.packet(listener)[1]), FRAME)
        self.play(2)
        self.wait_for(f"write {PLAYER} 2")
        listener.close()
        self.off()
        self.play(3)
        self.wait_for(f"write {PLAYER} 3")
        steps = self.fresh()
        self.assertFalse([step for step in steps if "TFA" in step or f" {PLAYER}" in step
                          and not step.startswith("write") or f" {SENSE}" in step])

    def test_ending_the_program_ends_the_recording(self):
        self.serve()
        listener = self.connect("microphone")
        self.packet(listener)
        self.fresh()
        self.program.send_signal(signal.SIGTERM)
        self.assertEqual(self.program.wait(5), 0)
        self.in_order(self.fresh(), f"close {RECORD}", "TX SMIC MUX1 = ZERO", "end")

    # Everything else

    def test_music_waits_for_the_end_of_a_call(self):
        self.serve()
        self.play(1, 3.3)
        self.wait_for(f"write {PLAYER} 1", 3)
        call = self.connect()
        self.assertEqual(self.ask(call, "earpiece"), "ok")
        self.in_order(self.fresh(), f"close {SENSE}", f"close {PLAYER}", f"open {HEAR}")
        self.play(2, 2)
        busy = self.busy()
        time.sleep(0.4)
        self.assertLess(self.busy() - busy, 0.1)
        self.assertEqual(self.fresh(), [])
        call.close()
        self.wait_for("TX SMIC MUX1 = ZERO")
        time.sleep(0.1)
        self.play(3, 2)
        self.wait_for(f"write {PLAYER} 3", 2)
        steps = self.fresh()
        self.assertEqual([step for step in steps if step.startswith("write")],
                         [f"write {PLAYER} 3"] * 2)
        self.in_order(steps, f"close {HEAR}", f"open {PLAYER} for this program", f"start {SENSE}",
                      f"write {PLAYER} 3")

    def test_a_call_comes_before_music_that_starts_at_the_same_moment(self):
        self.serve()
        self.program.send_signal(signal.SIGSTOP)
        call = self.connect()
        call.send(b"earpiece")
        self.play(1)
        self.program.send_signal(signal.SIGCONT)
        self.assertEqual(call.recv(64), b"ok")
        time.sleep(0.1)
        self.assertNotIn(f"open {PLAYER} for this program", self.steps())

    def test_music_needs_the_speakers_feedback(self):
        self.serve()
        self.fail_at(f"start {SENSE}")
        self.play(1, 2)
        self.wait_for(f"close {PLAYER}")
        steps = self.fresh()
        self.in_order(
            steps, f"format {AMPLIFIERS} 48000 2 3",
            f"link {AMPLIFIERS} a2000000=a2000001 ac000000=ac000002 / ef000000=0",
            f"sound {PLAYER} a1000000=a1000001 ab000000=1 / a4000000=0",
            f"open {PLAYER} for this program",
            f"setup {PLAYER} out format 2, 4 buffers of {FRAME}, from {FRAME}",
            f"set {PLAYER} tag 10a: 1800b921 6058100 60000 0", f"start {PLAYER}",
            f"start {SENSE}", f"close {SENSE}", f"close {PLAYER}")
        self.assertFalse([step for step in steps if step.startswith("write")])

    def test_music_plays_only_with_its_protection(self):
        self.serve()
        self.fail_at(f"set {PLAYER} tag 10a: 1800b921 6058100 60000 0")
        self.play(1, 2)
        self.wait_for(f"close {PLAYER}")
        self.assertNotIn(f"start {PLAYER}", self.steps())

    def test_the_speakers_rest_when_nothing_plays(self):
        self.serve()
        self.play(1)
        self.wait_for(f"write {PLAYER} 1")
        time.sleep(2.5)
        self.assertNotIn(f"stop {PLAYER}", self.steps())
        self.wait_for(f"close {PLAYER}")
        self.in_order(self.steps(), f"stop {SENSE}", f"stop {PLAYER}", f"close {PLAYER}")

    def tone(self, *options):
        return subprocess.run([self.built / "tabula-speaker", *options], cwd=self.root,
                              capture_output=True).returncode

    def test_a_tone_ends_what_could_not_start(self):
        self.fail_at(f"start {SENSE}")
        self.assertEqual(self.tone("--tone", "440", "--seconds", "0.1"), 0)
        self.in_order(self.fresh(), f"start {SENSE}", f"close {SENSE}", f"write {PLAYER} 0")
        self.fail_at(f"start {PLAYER}")
        self.assertEqual(self.tone("--tone", "440", "--seconds", "0.1"), 1)
        self.in_order(self.fresh(), f"start {PLAYER}", f"close {PLAYER}", "end")

    def test_tones_are_quiet_and_short(self):
        for bad in (["--tone", "440", "--level", "-10"], ["--tone", "100"], ["--tone", "440", "--seconds", "60"],
                    ["--tone", "440", "--calls", "call"], ["--tone", "440", "--microphone", "microphone"],
                    ["--tone", "440", "--volume", "16"], []):
            self.assertEqual(self.tone(*bad), 2, bad)
        self.assertEqual(self.steps(), [])
        self.assertEqual(self.tone("--tone", "440", "--seconds", "0.1", "--volume", "12",
                                   "--sense", "readings"), 0)
        self.in_order(
            self.steps(), f"sound {PLAYER} a1000000=a1000001 ab000000=1 / a4000000=3",
            f"start {PLAYER}", f"sound {SENSE} b1000000=b1000009 / a4000000=0",
            f"open {SENSE} for this program", f"start {SENSE}", f"write {PLAYER} 0",
            f"close {SENSE}", f"close {PLAYER}", "end")
        self.assertGreater((self.root / "readings").stat().st_size, 0)


if __name__ == "__main__":
    unittest.main()
