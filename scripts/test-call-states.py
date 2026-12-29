import os
from pathlib import Path
import subprocess
import tempfile
import unittest

SOURCE = Path(__file__).resolve().parents[1] / "os/oneplus12/modem/call-states.c"
GETTERS = ("qmi_indication_voice_all_call_status_output_get_call_information",
           "qmi_message_voice_get_all_call_info_output_get_call_information")
# Stands in for libqmi and ModemManager. Each argument is one report of the modem:
# calls as id:state:direction, separated by commas. It prints what ModemManager gets.
PROGRAM = r"""
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
struct call { uint8_t id; int state, type, direction, mode, multiparty, line; };
struct list { void *data; unsigned int length; };
#ifdef LIBRARY
static int give(struct list *output, struct list **calls) {
    if (output == NULL) return 0;
    if (calls != NULL) *calls = output;
    return 1;
}
int %s(void *output, struct list **calls, void **error) { (void)error; return give(output, calls); }
int %s(void *output, struct list **calls, void **error) { (void)error; return give(output, calls); }
#else
typedef int getter(void *output, struct list **calls, void **error);
getter %s, %s;
int main(int count, char **reports) {
    getter *get[] = {%s, %s};
    struct list *list = NULL;
    if (get[0](NULL, &list, NULL) || !get[0](&(struct list){0}, NULL, NULL)) return 1;
    for (int i = 1; i < count; i++) {
        struct call calls[8] = {0};
        struct list output = {calls, 0};
        for (char *part = strtok(reports[i], ","); part != NULL; part = strtok(NULL, ",")) {
            struct call *call = &calls[output.length++];
            int id;
            if (sscanf(part, "%%d:%%d:%%d", &id, &call->state, &call->direction) != 3) return 2;
            call->id = id, call->type = 2, call->mode = 4, call->multiparty = 7, call->line = 9;
        }
        if (!get[i %% 2](&output, &list, NULL) || list != &output) return 3;
        for (unsigned int j = 0; j < list->length; j++) {
            struct call *call = (struct call *)list->data + j;
            if (call->type != 2 || call->mode != 4 || call->multiparty != 7 || call->line != 9) return 4;
            printf("%%s%%d:%%d:%%d", j ? "," : "", call->id, call->state, call->direction);
        }
        printf("\n");
    }
    return 0;
}
#endif
""" % (GETTERS * 3)


class CallStateTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        temporary = tempfile.TemporaryDirectory()
        cls.addClassCleanup(temporary.cleanup)
        cls.root = Path(temporary.name)
        (cls.root / "program.c").write_text(PROGRAM)
        shared = "-shared", "-fPIC"
        for output, source, *options in (
                ("call-states.so", SOURCE, *shared, "-ldl"),
                ("libqmi.so", "program.c", "-DLIBRARY", *shared),
                ("program", "program.c", "-L.", "-lqmi", "-Wl,-rpath,$ORIGIN")):
            subprocess.run(["cc", "-O2", "-Wall", "-Wextra", "-Werror", "-o", output, source,
                            *options], cwd=cls.root, check=True)

    def reports(self, *reports):
        result = subprocess.run(
            [self.root / "program", *reports], capture_output=True, text=True, check=True,
            env={**os.environ, "LD_PRELOAD": str(self.root / "call-states.so")})
        self.log = result.stderr.splitlines()
        return result.stdout.splitlines()

    def test_known_states_stay_as_they_are(self):
        reports = [f"1:{state}:{direction}" for state in range(1, 11) for direction in (1, 2)]
        reports += reversed(reports)
        self.assertEqual(self.reports(*reports), reports)
        self.assertFalse([line for line in self.log if "taken as" in line])

    def test_an_announced_call_rings(self):
        self.assertEqual(
            self.reports("1:11:2", "1:10:2", "1:2:2", "1:3:2", "1:8:2", "1:9:2"),
            ["1:2:2", "1:10:2", "1:2:2", "1:3:2", "1:8:2", "1:9:2"])
        self.assertEqual(self.log[0],
                         "call-states: call 1, incoming, type 2, mode 4: state 11, taken as 2")
        self.assertEqual(len(self.log), 6)

    def test_no_unknown_state_gets_through(self):
        for state in (0, 11, 12, 255, 256, 0x7fffffff, -1):
            with self.subTest(state=state):
                self.assertEqual(self.reports(f"1:{state}:2", f"2:{state}:1", f"3:{state}:0"),
                                 ["1:2:2", "2:1:1", "3:9:0"])

    def test_a_call_keeps_its_state(self):
        self.assertEqual(self.reports("1:3:1", "1:11:1,2:11:2", "1:6:1,2:3:2", "1:0:1,2:0:2"),
                         ["1:3:1", "1:3:1,2:2:2", "1:6:1,2:3:2", "1:6:1,2:3:2"])

    def test_the_number_of_an_ended_call_is_used_again(self):
        self.assertEqual(self.reports("1:3:2", "1:9:2", "1:11:2"), ["1:3:2", "1:9:2", "1:2:2"])
        self.assertEqual(self.reports("1:3:2", "1:8:2", "1:11:2"), ["1:3:2", "1:8:2", "1:2:2"])
        self.assertEqual(self.reports("1:3:2", "", "1:11:2"), ["1:3:2", "", "1:2:2"])

    def test_writes_only_changes(self):
        self.reports("1:2:2", "1:2:2", "1:3:2", "1:3:2", "", "1:3:2", "5:3:0")
        self.assertEqual(self.log, [
            "call-states: call 1, incoming, type 2, mode 4: state 2",
            "call-states: call 1, incoming, type 2, mode 4: state 3",
            "call-states: call 1, incoming, type 2, mode 4: state 3",
            "call-states: call 5, unknown direction, type 2, mode 4: state 3"])

    def test_a_missing_library_changes_nothing(self):
        # If libqmi lacks a function some day, ModemManager gets "no calls".
        (self.root / "alone.c").write_text(
            f"int {GETTERS[0]}(void *, void **, void **);\n"
            f"int main(void) {{ void *calls = 0; return {GETTERS[0]}(0, &calls, 0) || calls; }}\n")
        subprocess.run(["cc", "-o", "alone", "alone.c", "./call-states.so"], cwd=self.root,
                       check=True)
        self.assertEqual(subprocess.run([self.root / "alone"], cwd=self.root).returncode, 0)


if __name__ == "__main__":
    unittest.main()
