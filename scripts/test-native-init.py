from pathlib import Path
import os
import shutil
import subprocess
import tempfile
import unittest

SCRIPTS = Path(__file__).resolve().parent


@unittest.skipUnless(shutil.which("cc"), "requires a C compiler")
class FirstProcessTests(unittest.TestCase):
    def run_program(self, name):
        with tempfile.TemporaryDirectory() as folder:
            program = Path(folder, "test")
            subprocess.run(["cc", "-Wall", "-Wextra", f'-DFOLDER="{folder}"', "-o", program,
                            SCRIPTS / name], check=True)
            result = subprocess.run([program], env=dict(os.environ, TMPDIR=folder),
                                    capture_output=True, text=True)
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

    def test_ends_every_start_as_it_should(self):
        self.run_program("test-native-init-start.c")

    def test_lights_the_screen_for_calls(self):
        self.run_program("test-native-init-screen.c")


if __name__ == "__main__":
    unittest.main()
