"""The script that builds the camera bundle, with stand-ins for Android's compilers and made-up inputs."""
import os
from pathlib import Path
import subprocess
import tempfile
import unittest

BUILD = Path(__file__).resolve().parents[1] / "os/oneplus12/camera/build-camera.sh"
INPUTS = ("ANDROID_NDK", "AIDL", "AOSP_INTERFACES", "CAMERA_HEADERS", "ANDROID_LIBRARIES", "LINKER_CONFIG")
FILES = ("bin/tabula-android", "own/bin/tabula-camera", "own/bin/seal", "own/lib/libtabula-android.so",
         "own/ld.config.txt")
# The parts of Android's camera interface, each in the version that the phone's camera service speaks.
PARTS = {
    "camera/device/aidl/aidl_api/android.hardware.camera.device": 2,
    "camera/provider/aidl/aidl_api/android.hardware.camera.provider": 2,
    "camera/common/aidl/aidl_api/android.hardware.camera.common": 1,
    "camera/metadata/aidl/aidl_api/android.hardware.camera.metadata": 2,
    "graphics/common/aidl/aidl_api/android.hardware.graphics.common": 6,
    "common/aidl/aidl_api/android.hardware.common": 2,
    "common/fmq/aidl/aidl_api/android.hardware.common.fmq": 1,
}
ALLOWED = "namespace.default.permitted.paths += /own\n"
ANDROIDS_CONFIGURATION = """dir.system = /system/bin/
[system]
namespace.default.search.paths = /system/${LIB}
namespace.default.permitted.paths = /system/${LIB}/drm
namespace.default.permitted.paths += /system/${LIB}/extractors
namespace.other.permitted.paths = /apex
[vendor]
namespace.default.permitted.paths = /odm
namespace.default.permitted.paths += /vendor
"""
# Each writes down how it was called and makes the file that it was asked for.
COMPILER = r'''#!/bin/sh
echo "$(basename "$0") $*" >> "$TEST/calls"
if [ -n "${BROKEN:-}" ]; then case "$*" in *"$BROKEN"*) exit 1 ;; esac; fi
while [ $# -gt 1 ]; do
    if [ "$1" = -o ]; then echo "made by $(basename "$0")" > "$2"; fi
    shift
done
'''
ARCHIVER = r'''#!/bin/sh
echo "llvm-ar $*" >> "$TEST/calls"
shift
archive=$1
shift
printf '%s\n' "$@" > "$archive"
'''
AIDL = r'''#!/bin/sh
echo "aidl $*" >> "$TEST/calls"
[ "${BROKEN:-}" != aidl ] || exit 1
[ -z "${NO_CODE:-}" ] || exit 0
for word in "$@"; do
    case $word in
    *.aidl) mkdir -p src/made include/aidl && echo "// from $word" > "src/made/$(basename "$word" .aidl).cpp" ;;
    esac
done
'''


class BuildTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.folder = Path(temporary.name)
        self.bundle = self.folder / "made/bundle"
        self.temporary = self.folder / "temporary"
        self.temporary.mkdir()
        tools = self.folder / "ndk/toolchains/llvm/prebuilt/linux-x86_64/bin"
        tools.mkdir(parents=True)
        for name, text in (("aarch64-linux-android35-clang", COMPILER), ("aarch64-linux-android35-clang++", COMPILER),
                           ("llvm-ar", ARCHIVER)):
            self.program(tools / name, text)
        self.program(self.folder / "aidl", AIDL)
        self.program(self.folder / "cc", COMPILER)
        for number, (part, version) in enumerate(PARTS.items(), 1):
            root = self.folder / "interfaces" / part / str(version)
            (root / "android/hardware").mkdir(parents=True)
            (root / ".hash").write_text(f"hash-{number}\nan older hash\n")
            (root / f"android/hardware/Part{number}.aidl").write_text("interface\n")
        (self.folder / "headers/system").mkdir(parents=True)
        (self.folder / "headers/system/camera_metadata_tags.h").write_text("\n")
        (self.folder / "lib64").mkdir()
        for name in ("libbinder_ndk.so", "libnativewindow.so"):
            (self.folder / "lib64" / name).write_text("\n")
        (self.folder / "ld.config.txt").write_text(ANDROIDS_CONFIGURATION)
        self.inputs = {
            "ANDROID_NDK": self.folder / "ndk", "AIDL": self.folder / "aidl",
            "AOSP_INTERFACES": self.folder / "interfaces", "CAMERA_HEADERS": self.folder / "headers",
            "ANDROID_LIBRARIES": self.folder / "lib64", "LINKER_CONFIG": self.folder / "ld.config.txt",
        }

    @staticmethod
    def program(path, text):
        path.write_text(text)
        path.chmod(0o755)

    def build(self, without=(), **more):
        environment = {name: value for name, value in os.environ.items() if name not in INPUTS}
        environment.update({name: str(value) for name, value in self.inputs.items() if name not in without})
        environment.update({"TEST": str(self.folder), "CC": str(self.folder / "cc"), "TMPDIR": str(self.temporary),
                            "JOBS": "3", **more})
        return subprocess.run(["sh", BUILD, self.bundle], capture_output=True, text=True, env=environment)

    def calls(self, start=""):
        calls = self.folder / "calls"
        return [line for line in (calls.read_text().splitlines() if calls.exists() else []) if line.startswith(start)]

    def assert_nothing_built(self, result, message):
        self.assertNotEqual(result.returncode, 0)
        self.assertIn(message, result.stderr)
        self.assertFalse(self.bundle.exists(), "an error must leave no half of a bundle")
        self.assertFalse(list(self.temporary.iterdir()), "the work folder must be gone")

    def test_builds_the_five_files_of_the_bundle(self):
        result = self.build()
        self.assertEqual(result.returncode, 0, result.stderr)
        built = [str(path.relative_to(self.bundle)) for path in self.bundle.rglob("*") if path.is_file()]
        self.assertEqual(sorted(built), sorted(FILES))
        self.assertEqual((self.bundle / "bin/tabula-android").read_text(), "made by cc\n")
        self.assertEqual((self.bundle / "own/bin/seal").read_text(), "made by aarch64-linux-android35-clang\n")
        self.assertEqual((self.bundle / "own/bin/tabula-camera").read_text(),
                         "made by aarch64-linux-android35-clang++\n")
        self.assertFalse(list(self.temporary.iterdir()), "the work folder must be gone")
        # The launcher runs on Tabula, where it must not need Android's or any other libraries.
        launcher, = self.calls("cc ")
        self.assertIn(" -static ", launcher)
        self.assertIn(" -Werror ", launcher)
        # Our camera program is linked against the phone's own libraries, which come before the NDK's.
        program, = (call for call in self.calls("aarch64-linux-android35-clang++ ") if "tabula-camera.cpp" in call)
        self.assertIn(f" -L {self.folder / 'lib64'} -lbinder_ndk -lnativewindow ", program)
        self.assertIn(" -DBINDER_STABILITY_SUPPORT ", program)
        self.assertIn("libcamera-aidl.a ", program)

    def test_every_part_of_the_interface_is_made_in_the_version_that_the_phone_speaks(self):
        self.assertEqual(self.build().returncode, 0)
        made = self.calls("aidl ")
        self.assertEqual(len(made), len(PARTS))
        for number, (part, version) in enumerate(PARTS.items(), 1):
            call, = (call for call in made if f"/{part}/{version}/android/hardware/Part{number}.aidl" in call)
            self.assertIn(f" --version {version} --hash hash-{number} ", call)
            self.assertIn(" --lang=ndk --structured --stability vintf ", call)
            # Each part may use every other one.
            for other, its in PARTS.items():
                self.assertIn(f" -I {self.folder / 'interfaces' / other / str(its)} ", call)
        compiled = [call for call in self.calls("aarch64-linux-android35-clang++ ") if " -c " in call]
        self.assertEqual(sorted(call.split(" -c ")[1] for call in compiled),
                         sorted(f"src/made/Part{number}.cpp -o obj/{number}.o" for number in range(1, len(PARTS) + 1)))
        for call in compiled:
            self.assertIn(" -DBINDER_STABILITY_SUPPORT ", call)
        archive, = self.calls("llvm-ar ")
        objects = " ".join(f"obj/{n}.o" for n in range(1, len(PARTS) + 1))
        self.assertEqual(archive, f"llvm-ar rcs libcamera-aidl.a {objects}")

    def test_no_folder_of_this_computer_gets_into_androids_programs(self):
        self.assertEqual(self.build().returncode, 0)
        calls = self.calls("aarch64-linux-android35-clang")
        self.assertEqual(len(calls), len(PARTS) + 3)
        tools = self.folder / "ndk/toolchains/llvm/prebuilt/linux-x86_64/bin"
        for call in calls:
            self.assertIn(f" -ffile-prefix-map={tools}/../=ndk/ ", call)
            self.assertRegex(call, rf" -ffile-prefix-map={self.temporary}/[^ /]+/= ")

    def test_androids_programs_may_load_our_library(self):
        self.assertEqual(self.build().returncode, 0)
        made = (self.bundle / "own/ld.config.txt").read_text()
        self.assertEqual(made, ANDROIDS_CONFIGURATION
                         .replace("namespace.default.permitted.paths = /system/${LIB}/drm\n",
                                  "namespace.default.permitted.paths = /system/${LIB}/drm\n" + ALLOWED)
                         .replace("namespace.default.permitted.paths = /odm\n",
                                  "namespace.default.permitted.paths = /odm\n" + ALLOWED))

    def test_a_configuration_that_allows_it_already_stays_as_it_is(self):
        ready = ANDROIDS_CONFIGURATION + ALLOWED
        self.inputs["LINKER_CONFIG"].write_text(ready)
        self.assertEqual(self.build().returncode, 0)
        self.assertEqual((self.bundle / "own/ld.config.txt").read_text(), ready)

    def test_a_file_that_is_not_androids_configuration_is_refused(self):
        self.inputs["LINKER_CONFIG"].write_text("something = else\n")
        self.assert_nothing_built(self.build(), "LINKER_CONFIG is not what Android's linkerconfig writes")

    def test_an_input_that_is_not_given_or_not_there_is_named(self):
        for name in INPUTS:
            with self.subTest(name=name):
                self.assert_nothing_built(self.build(without=(name,)), f"error: {name} is not set")
                nowhere = self.build(**{name: str(self.folder / "nowhere")})
                self.assert_nothing_built(nowhere, f"error: {name}: there is no ")
        self.assertEqual(self.calls(), [])

    def test_an_input_that_lacks_what_is_needed_of_it_is_refused(self):
        for path, message in (
            ("ndk/toolchains/llvm/prebuilt/linux-x86_64/bin/aarch64-linux-android35-clang++",
             "ANDROID_NDK has no compiler"),
            ("headers/system/camera_metadata_tags.h", "CAMERA_HEADERS has no system/camera_metadata_tags.h"),
            ("lib64/libbinder_ndk.so", "ANDROID_LIBRARIES has no libbinder_ndk.so"),
            ("lib64/libnativewindow.so", "ANDROID_LIBRARIES has no libnativewindow.so"),
            ("interfaces/common/fmq/aidl/aidl_api/android.hardware.common.fmq/1/.hash",
             "AOSP_INTERFACES has no common/fmq/aidl/aidl_api/android.hardware.common.fmq/1"),
        ):
            with self.subTest(path=path):
                kept = (self.folder / path).read_bytes()
                (self.folder / path).unlink()
                self.assert_nothing_built(self.build(), message)
                self.program(self.folder / path, kept.decode())
        self.assert_nothing_built(self.build(CC=str(self.folder / "no-compiler")), "an ARM64 C compiler is required")
        self.assertEqual(self.calls(), [])

    def test_an_error_of_any_compiler_leaves_no_bundle(self):
        for broken in ("aidl", "Part3.cpp", "preload.c", "seal.c", "tabula-camera.cpp", "tabula-android.c"):
            with self.subTest(broken=broken):
                result = self.build(BROKEN=broken)
                self.assertNotEqual(result.returncode, 0)
                self.assertFalse(self.bundle.exists())
                self.assertFalse(list(self.temporary.iterdir()))
        self.assert_nothing_built(self.build(NO_CODE="1"), "aidl made no code")

    def test_what_is_in_the_folder_already_stays_and_the_five_files_are_replaced(self):
        (self.bundle / "own/bin").mkdir(parents=True)
        (self.bundle / "notes.txt").write_text("kept")
        (self.bundle / "own/bin/seal").write_text("older")
        self.assertEqual(self.build().returncode, 0)
        self.assertEqual((self.bundle / "notes.txt").read_text(), "kept")
        self.assertEqual((self.bundle / "own/bin/seal").read_text(), "made by aarch64-linux-android35-clang\n")


if __name__ == "__main__":
    unittest.main()
