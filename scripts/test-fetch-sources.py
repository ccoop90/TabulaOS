import importlib.util
from pathlib import Path
import tempfile
import unittest

spec = importlib.util.spec_from_file_location(
    "fetch_sources", Path(__file__).resolve().parents[1] / "os/oneplus12/fetch-sources.py"
)
fetcher = importlib.util.module_from_spec(spec)
spec.loader.exec_module(fetcher)


class SourceFetchTests(unittest.TestCase):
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
