import importlib.util
from pathlib import Path
import unittest

spec = importlib.util.spec_from_file_location("power_keys", Path(__file__).with_name("power-key-monitor.py"))
host = importlib.util.module_from_spec(spec)
spec.loader.exec_module(host)


class PowerKeyTests(unittest.TestCase):
    def test_requires_both_keys_for_two_seconds(self):
        combination = host.Combination()
        self.assertFalse(combination.update({host.POWER}, 0))
        self.assertFalse(combination.update({host.VOLUME_UP}, 5))
        both = {host.POWER, host.VOLUME_UP}
        self.assertFalse(combination.update(both, 10))
        self.assertFalse(combination.update(both, 11.999))
        self.assertTrue(combination.update(both, 12))
        self.assertFalse(combination.update(both, 100))

    def test_release_resets_hold_and_allows_next_request(self):
        combination = host.Combination()
        both = {host.POWER, host.VOLUME_UP}
        self.assertFalse(combination.update(both, 0))
        self.assertFalse(combination.update(set(), 1))
        self.assertFalse(combination.update(both, 2))
        self.assertFalse(combination.update(both, 3))
        self.assertTrue(combination.update(both, 4))
        self.assertFalse(combination.update({host.POWER}, 5))
        self.assertFalse(combination.update(both, 6))
        self.assertTrue(combination.update(both, 8))


if __name__ == "__main__":
    unittest.main()
