"""Cases no sample session contains. Run with python3 -m unittest from tools/."""
import types
import unittest

from validate_ptx_mixer import AUDIO, MASTER, Desk, behind_fader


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


class PathsWithoutChannels(unittest.TestCase):
    def test_a_master_still_controls_them_by_identity(self):
        def strip(kind, volume):
            feed = {"to": ["bare"], "post": True, "follow": False, "pan": None,
                    "volume": [(0, volume)], "mute": [(0, 0)]}
            return {"kind": kind, "name": "", "on": True, "mono": False, "in": None,
                    "main": feed, "sends": [], "inserts": []}

        track = strip(AUDIO, 0)
        bare = types.SimpleNamespace(paths={"bare": ((), False)}, speakers=set(), strips=[track])
        self.assertEqual(Desk(bare).run(track, (1., 1.), 0), [0., 0.])
        bare.strips.append(strip(MASTER, -60))
        seen = []
        desk = Desk(bare)
        inner = desk.run
        desk.run = lambda s, *rest: seen.append(s["kind"]) or inner(s, *rest)
        desk.run(track, (1., 1.), 0)
        self.assertEqual(seen, [AUDIO, MASTER])


if __name__ == "__main__":
    unittest.main()
