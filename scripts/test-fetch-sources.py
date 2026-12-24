import contextlib
import importlib.util
import io
from pathlib import Path
import sys
import tempfile
import unittest
from unittest import mock

spec = importlib.util.spec_from_file_location(
    "fetch_sources", Path(__file__).resolve().parents[1] / "os/oneplus12/fetch-sources.py"
)
fetcher = importlib.util.module_from_spec(spec)
spec.loader.exec_module(fetcher)


class SourceFetchTests(unittest.TestCase):
    def test_x86_linux_fetches_pinned_sources(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)

            def fake_fetch(path, url, revision):
                path.mkdir(parents=True)
                return {"revision": revision, "url": url, "clean": True}

            with mock.patch.object(fetcher.platform, "system", return_value="Linux"), \
                    mock.patch.object(fetcher.platform, "machine", return_value="x86_64"), \
                    mock.patch.object(fetcher, "fetch", side_effect=fake_fetch) as fetch, \
                    mock.patch.object(sys, "argv", ["fetch-sources.py", directory]), \
                    contextlib.redirect_stdout(io.StringIO()):
                self.assertEqual(fetcher.main(), 0)

            self.assertEqual(fetch.call_count, len(fetcher.port.SOURCE_REVISIONS))
            for repo, revision in fetcher.port.SOURCE_REVISIONS.items():
                fetch.assert_any_call(
                    root / "sources" / fetcher.SOURCE_NAMES[repo],
                    f"https://github.com/LineageOS/{repo}.git", revision,
                )
            self.assertEqual((root / "sources/sm8650-modules").resolve(),
                             root / "sources/modules")
            self.assertEqual((root / "sources/sm8650-devicetrees").resolve(),
                             root / "sources/devicetrees")

    def test_non_linux_fails_before_fetching(self):
        with tempfile.TemporaryDirectory() as directory, \
                mock.patch.object(fetcher.platform, "system", return_value="Windows"), \
                mock.patch.object(fetcher, "fetch") as fetch, \
                mock.patch.object(sys, "argv", ["fetch-sources.py", directory]), \
                contextlib.redirect_stderr(io.StringIO()):
            self.assertEqual(fetcher.main(), 1)
            fetch.assert_not_called()

    def test_fetch_is_pinned_repeatable_and_refuses_local_changes(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            origin = root / "origin"
            origin.mkdir()
            fetcher.git(origin, "init")
            fetcher.git(origin, "config", "user.email", "test@example.invalid")
            fetcher.git(origin, "config", "user.name", "Test")
            (origin / "file").write_text("reference")
            fetcher.git(origin, "add", "file")
            fetcher.git(origin, "commit", "-m", "fixture")
            revision = fetcher.git(origin, "rev-parse", "HEAD")
            checkout = root / "checkout"
            result = fetcher.fetch(checkout, str(origin), revision)
            self.assertEqual(result["revision"], revision)
            self.assertEqual(fetcher.fetch(checkout, str(origin), revision), result)
            with self.assertRaisesRegex(ValueError, "remote"):
                fetcher.fetch(checkout, "different", revision)
            with self.assertRaisesRegex(ValueError, "revision differs"):
                fetcher.fetch(checkout, str(origin), "0" * 40)
            (checkout / "file").write_text("local edit")
            with self.assertRaisesRegex(ValueError, "modified"):
                fetcher.fetch(checkout, str(origin), revision)
            self.assertEqual((checkout / "file").read_text(), "local edit")

    def test_non_git_directory_is_preserved(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / "file").write_text("keep")
            with self.assertRaisesRegex(ValueError, "nonempty"):
                fetcher.fetch(root, "unused", "0" * 40)
            self.assertEqual((root / "file").read_text(), "keep")


if __name__ == "__main__":
    unittest.main()
