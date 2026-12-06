import importlib.util
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch
from types import SimpleNamespace

spec = importlib.util.spec_from_file_location(
    "external_modules",
    Path(__file__).resolve().parents[1] / "os/oneplus12/build-external-modules.py",
)
builder = importlib.util.module_from_spec(spec)
spec.loader.exec_module(builder)


class ExternalModuleTests(unittest.TestCase):
    def test_native_environment_rejects_other_hosts(self):
        with patch.object(builder.platform, "system", return_value="Linux"), \
                patch.object(builder.platform, "machine", return_value="x86_64"):
            self.assertRaises(ValueError, builder.native_environment, Path("/unused"))

    def test_native_environment_requires_matching_source_and_architecture(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            toolchain = root / "toolchains/clang-native"
            toolchain.mkdir(parents=True)
            marker = toolchain / "build-provenance.json"
            marker.write_text(json.dumps({"revision": "wrong", "host": "aarch64"}))
            with patch.object(builder.platform, "system", return_value="Linux"), \
                    patch.object(builder.platform, "machine", return_value="aarch64"):
                self.assertRaises(ValueError, builder.native_environment, root)
                version = "clang version 21.0.0\nTarget: aarch64-unknown-linux-gnu"
                marker.write_text(json.dumps({
                    "revision": "5e96669f06077099aa41290cdb4c5e6fa0f59349",
                    "host": "aarch64", "compiler_version": version,
                }))
                with patch.object(builder.subprocess, "check_output", return_value="X86-64"):
                    self.assertRaises(ValueError, builder.native_environment, root)
                with patch.object(builder.subprocess, "check_output",
                                  side_effect=["Machine: AArch64"] * 8 + [version]):
                    environment, compiler = builder.native_environment(root)
                    self.assertEqual(compiler, "clang version 21.0.0")
                    self.assertTrue(environment["PATH"].startswith(str(toolchain / "bin")))

    def test_preserves_device_order_and_kbuild_method(self):
        config = (
            "TARGET_KERNEL_EXT_MODULES := \\\n"
            "    qcom/first \\\n"
            "    qcom/second\n"
            "\n"
            "TARGET_KERNEL_EXT_MODULES += \\\n"
            "    oplus/touch:kbuild\n"
        )
        self.assertEqual(
            builder.module_targets(config),
            ["qcom/first", "qcom/second", "oplus/touch:kbuild"],
        )

    def test_rejects_unsafe_or_unknown_targets(self):
        for target in ("../outside", "/absolute", "qcom/test:unknown", "$(command)", "x;command"):
            with self.subTest(target=target):
                self.assertRaises(
                    ValueError, builder.module_targets,
                    "TARGET_KERNEL_EXT_MODULES := " + target + "\n",
                )

    def test_requires_module_list(self):
        self.assertRaises(ValueError, builder.module_targets, "TARGET_BOARD_PLATFORM := pineapple\n")

    def prepare_build(self, root):
        output = root / "out/waffle-diagnostic"
        output.mkdir(parents=True)
        (output / "Module.symvers").write_text("symbols")
        (output / ".config").write_text('CONFIG_CC_VERSION_TEXT="clang version 21.0.0"\n')
        (root / "sources/modules-build/qcom").mkdir(parents=True)
        (root / "sources/common").mkdir(parents=True)
        (root / "sources/common/BoardConfigCommon.mk").write_text(
            "TARGET_BOARD_PLATFORM := pineapple\n"
            "TARGET_KERNEL_EXT_MODULES := qcom/first qcom/second:kbuild\n"
        )
        return root / "out/external-build-progress.json"

    def test_parallel_resume_preserves_order_and_previous_log(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            progress = self.prepare_build(root)
            previous = {"target": "qcom/first", "exit_code": 0, "log": "previous.log"}
            progress.write_text(json.dumps([previous]))
            log = root / "out/external-qcom_second.log"
            log.write_text("previous interrupted run\n")
            with patch.object(builder.sys, "argv",
                              ["build", str(root), "--jobs", "8", "--resume"]), \
                    patch.object(builder, "native_environment",
                                 return_value=({}, "clang version 21.0.0")), \
                    patch.object(builder.subprocess, "run",
                                 return_value=SimpleNamespace(returncode=0)) as run:
                self.assertEqual(builder.main(), 0)
            run.assert_called_once()
            command = run.call_args.args[0]
            self.assertIn("-j8", command)
            self.assertIn("M=../modules-build/qcom/second", command)
            self.assertEqual(command[-1], "modules")
            self.assertEqual(json.loads(progress.read_text())[0], previous)
            self.assertEqual(log.read_text(), "previous interrupted run\n")

    def test_resume_rejects_failed_or_reordered_progress(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            progress = self.prepare_build(root)
            for entries in ([{"target": "qcom/first", "exit_code": 1}],
                            [{"target": "qcom/second:kbuild", "exit_code": 0}]):
                with self.subTest(entries=entries):
                    progress.write_text(json.dumps(entries))
                    with patch.object(builder.sys, "argv", ["build", str(root), "--resume"]), \
                            patch.object(builder, "native_environment",
                                         return_value=({}, "clang version 21.0.0")), \
                            patch.object(builder.subprocess, "run") as run:
                        self.assertRaises(ValueError, builder.main)
                    run.assert_not_called()

    def test_rejects_invalid_worker_counts_before_building(self):
        for jobs in ("0", "19"):
            with patch.object(builder.sys, "argv", ["build", "/unused", "--jobs", jobs]), \
                    patch.object(builder, "native_environment") as native:
                self.assertRaises(ValueError, builder.main)
                native.assert_not_called()


if __name__ == "__main__":
    unittest.main()
