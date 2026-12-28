"""Cases no sample session contains. Run with python3 -m unittest from tools/."""
import unittest

from validate_ptx_mixer import MASTER, behind_fader


def master(volume, on=True):
    return {"kind": MASTER, "name": "Top", "on": on, "inserts": ["comp"],
            "main": {"volume": [(0, volume)], "mute": [(0, 0)]}}


class MasterInserts(unittest.TestCase):
    def setUp(self):
        self.fader = {"name": "Top", "inserts": [], "routing": {"output": "Top inserts"}}
        self.after = {"name": "Top inserts", "inserts": ["comp"]}

    def test_a_lowered_fader_needs_its_inserts_behind_it(self):
        self.assertIs(behind_fader(master(-60), self.fader, [self.after]), self.after)

    def test_inserts_ahead_of_a_lowered_fader_are_refused(self):
        self.fader["inserts"], self.after["inserts"] = ["comp"], []
        with self.assertRaises(AssertionError):
            behind_fader(master(-60), self.fader, [self.after])

    def test_a_resting_fader_keeps_its_own_inserts(self):
        self.fader["inserts"] = ["comp"]
        self.assertIs(behind_fader(master(0), self.fader, []), self.fader)

    def test_an_inactive_master_is_split_too(self):
        self.assertIs(behind_fader(master(0, on=False), self.fader, [self.after]), self.after)


if __name__ == "__main__":
    unittest.main()
