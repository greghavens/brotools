"""Offline interoperability tests. No the source workstation process or audio device required."""
from copy import deepcopy
import hashlib
import json
import os
from pathlib import Path
import struct
import subprocess
import tempfile
import unittest
from unittest.mock import patch
import wave

from google.protobuf.json_format import MessageToDict
from ptsl import PTSL_pb2 as pt
from ptsl.builders.export_text_builder import ExportSessionTextBuilder
from capture_session import capture, publish, pages

APP = Path(__file__).resolve().parents[1] / "target/release" / (
    "brotools.exe" if os.name == "nt" else "brotools"
)
CONVERT = APP.parent / "examples" / ("convert" + APP.suffix)


def message(proto):
    return MessageToDict(proto, preserving_proto_field_name=True,
                         always_print_fields_with_no_presence=True)


class Fixture:
    """Exercise the client builders against typed synthetic application responses."""
    def __init__(self, path):
        self.source = path
        self.client = self
        start = pt.TimelineLocation(location="3", time_type=pt.TLType_Samples)
        end = pt.TimelineLocation(location="6", time_type=pt.TLType_Samples)
        self.tables = {
            pt.CId_GetTrackList: ("track_list", [
                pt.Track(id="t", name="Guitare é", type=pt.TType_Audio, format=pt.TFormat_Mono,
                         track_attributes=pt.TrackAttributes(is_muted=False, contains_clips=True)),
                pt.Track(id="v", name="Picture", type=pt.VideoTrack),
            ]),
            pt.CId_GetFileLocation: ("file_locations", [
                pt.FileLocation(file_id="f", path=r"C:\Sessions\Media\Guitar.wav"),
            ]),
            pt.CId_GetClipList: ("clips", [
                pt.Clip(clip_id="c", file_id="f", clip_type=pt.ClipType_Audio,
                        src_start_point=pt.MediaTimePosition(position=1, time_type=pt.BTType_Samples),
                        src_end_point=pt.MediaTimePosition(position=4, time_type=pt.BTType_Samples)),
            ]),
            pt.CId_GetTrackPlaylists: ("playlists", [
                pt.Playlist(playlist_id="p", playlist_type=pt.PType_Main),
                pt.Playlist(playlist_id="a", playlist_type=pt.PType_Alternate),
            ]),
            pt.CId_GetPlaylistElements: ("elements_list", [
                pt.PlaylistElement(start_time=start, play_time=start, stop_time=end, end_time=end,
                                   channel_clips=[pt.PlaylistElementClip(clip_id="c")]),
            ]),
            pt.CId_GetMemoryLocations: ("memory_locations", [pt.MemoryLocation(name="Verse")]),
        }

    def run_command(self, command, request):
        field, rows = self.tables[command]
        if command == pt.CId_GetPlaylistElements:
            assert request["time_format"] == "TLType_Samples"
            if request["playlist_id"] == "a":
                rows = []
        offset = request["pagination_request"]["offset"]
        # A smaller server-side limit forces pagination even for tiny fixtures.
        return {field: [message(v) for v in rows[offset:offset + 1]],
                "pagination_response": {"total": len(rows), "offset": offset, "limit": 1}}

    def run(self, operation):
        assert operation.command_id() == pt.CId_ExportSessionInfoAsText
        assert operation.request.include_plugin_list
        assert operation.request.track_offset_options == pt.Samples
        assert operation.request.output_type == pt.ESI_String
        operation.response = pt.ExportSessionInfoAsTextResponseBody(session_info="Mix metadata")

    def session_name(self):
        return self.source.stem

    def session_path(self):
        return str(self.source)

    def get_session_ids(self):
        return pt.GetSessionIDsResponseBody(instance_id="example")

    def session_sample_rate(self):
        return 48000

    def session_timecode_rate(self):
        return 1

    def session_start_time(self):
        return "01:00:00:00"

    def session_bit_depth(self):
        return 1

    def export_session_as_text(self):
        return ExportSessionTextBuilder(self)


class Bridge(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.ptx = self.root / "Example.ptx"
        self.ptx.write_bytes(b"synthetic file identity only")
        self.snapshot = self.ptx.with_suffix(".ptbridge")
        self.media = self.root / "Guitar.wav"
        with wave.open(str(self.media), "wb") as w:
            w.setparams((1, 2, 48000, 0, "NONE", ""))
            w.writeframes(struct.pack("<hhhh", 1, 8192, 16384, -4096))
        self.data = capture(Fixture(self.ptx), self.ptx, pt)
        self.dest = self.root / "project"

    def convert(self, source, success, takes=False, verified=False):
        proc = subprocess.run([CONVERT, *(["--takes"] if takes else []), *(["--require-hashes"] if verified else []), source, self.root, self.dest],
                              capture_output=True, timeout=30)
        self.assertEqual(proc.returncode == 0, success, proc.stderr)
        self.assertEqual(self.dest.exists(), success)

    def test_capture_and_paired_import(self):
        self.assertEqual(self.data["session_text"], "Mix metadata")
        self.assertEqual(self.data["session_ids"]["instance_id"], "example")
        self.assertIn("unsaved edits", self.data["warnings"][0])
        self.assertEqual(len(self.data["warnings"]), 1)
        self.assertEqual(self.data["locations"][0]["name"], "Verse")
        publish(self.data, self.snapshot)
        original = self.snapshot.read_bytes()
        with self.assertRaises(FileExistsError):
            publish({}, self.snapshot)
        self.convert(self.ptx, True)
        self.assertEqual(self.ptx.read_bytes(), b"synthetic file identity only")
        self.assertEqual(self.snapshot.read_bytes(), original)
        self.assertEqual((self.dest / "Source.ptbridge").read_bytes(), original)
        report = json.loads((self.dest / "Import.json").read_bytes())
        self.assertIn("Picture", str(report["warnings"]))
        self.assertIn("unsaved edits", str(report["warnings"]))
        self.assertIn("alternate_playlists", str(report["warnings"]))
        session = self.dest / "Session.brotools"
        track, = json.loads(session.read_bytes())["tracks"]
        self.assertEqual(track["name"], "Guitare é")
        clip, = track["clips"]
        self.assertEqual(clip["sha256"], hashlib.sha256(self.media.read_bytes()).hexdigest())
        for path in (self.ptx, self.snapshot, self.media):
            path.unlink()
        render = self.root / "mix.wav"
        subprocess.run([APP, "render", session, render], check=True, timeout=30)
        result = render.read_bytes()
        self.assertEqual(list(struct.iter_unpack("<ff", result[result.index(b"data")+8:])),
                         [(x, x) for x in (0, 0, 0, 0.25, 0.5, -0.125)])

    def read_render(self, doc, suffix):
        path = self.root / f"mix-{suffix}.wav"
        subprocess.run([APP, "render", doc, path], check=True, timeout=30)
        raw = path.read_bytes()
        return list(struct.iter_unpack("<ff", raw[raw.index(b"data")+8:]))

    def test_takes_are_portable_editable_and_silent_until_chosen(self):
        alt = deepcopy(self.data["elements"]["p"][0])
        self.data["playlists"]["t"][1]["playlist_name"] = "Pickup α"
        for key in ("start_time", "play_time", "stop_time", "end_time"):
            alt[key]["location"] = str(int(alt[key]["location"]) + 2)
        self.data["elements"]["a"] = [alt]
        publish(self.data, self.snapshot)
        self.convert(self.ptx, True, takes=True)
        self.media.unlink()
        session = self.dest / "Session.brotools"
        doc = json.loads(session.read_bytes())
        main, take = doc["tracks"]
        self.assertIn("Pickup α", take["name"])
        self.assertTrue(take["mute"])
        self.assertFalse(main["mute"])
        self.assertEqual(take["clips"][0]["start"], 5)
        self.assertEqual(take["clips"][0]["offset"], 1)
        self.assertEqual(len(list((self.dest / "Audio").iterdir())), 1)
        self.assertEqual(self.read_render(session, "main"),
                         [(x, x) for x in (0, 0, 0, .25, .5, -.125, 0, 0)])
        main["mute"], take["mute"] = True, False
        selected = self.dest / "Pickup.brotools"
        selected.write_text(json.dumps(doc), encoding="utf-8")
        self.assertEqual(self.read_render(selected, "take"),
                         [(x, x) for x in (0, 0, 0, 0, 0, .25, .5, -.125)])
        report = json.loads((self.dest / "Import.json").read_bytes())
        self.assertEqual([p["playlist_id"] for p in report["playlists"]], ["p", "a"])
        self.assertEqual([e["track_index"] for e in report["events"]], [0, 1])

    def test_unavailable_take_is_explicit_and_atomic(self):
        event = deepcopy(self.data["elements"]["p"][0])
        event["channel_clips"][0]["clip_id"] = "offline"
        self.data["elements"]["a"] = [event]
        publish(self.data, self.snapshot)
        self.convert(self.snapshot, False, takes=True)
        self.convert(self.snapshot, True)

    def split_session(self):
        self.data["tracks"][0]["format"] = "TFormat_Stereo"
        self.data["files"][0]["path"] = "Dialog.L.wav"
        self.data["files"].append(dict(file_id="r", path="Dialog.R.wav"))
        self.data["clips"].append(dict(self.data["clips"][0], file_id="r", clip_id="right"))
        # Reverse channel rows on purpose so channel identity drives placement.
        channels = self.data["elements"]["p"][0]["channel_clips"]
        channels.insert(0, dict(channels[0], clip_id="right"))
        self.media.rename(self.root / "Dialog.L.wav")
        with wave.open(str(self.root / "Dialog.R.wav"), "wb") as wav:
            wav.setparams((1, 2, 48000, 0, "NONE", ""))
            wav.writeframes(struct.pack("<hhhh", 0, -4096, 16384, 8192))

    def test_split_audio_round_trip(self):
        self.split_session()
        publish(self.data, self.snapshot)
        self.convert(self.snapshot, True)
        session = self.dest / "Session.brotools"
        left, right = json.loads(session.read_bytes())["tracks"]
        self.assertEqual([left["balance"], right["balance"]], [-1, 1])
        self.assertEqual([t["take"]["side"] for t in (left, right)], [1, 2])
        self.assertEqual(left["take"]["group"], right["take"]["group"])
        self.assertEqual(self.read_render(session, "stereo"),
                         [(0, 0)] * 3 + [(.25, -.125), (.5, .5), (-.125, .25)])

    def test_split_take_and_empty_main_are_paired(self):
        self.split_session()
        self.data["elements"]["a"], self.data["elements"]["p"] = self.data["elements"]["p"], []
        publish(self.data, self.snapshot)
        self.convert(self.snapshot, True, takes=True)
        tracks = json.loads((self.dest / "Session.brotools").read_bytes())["tracks"]
        self.assertEqual([(t["take"]["lane"], t["take"]["side"]) for t in tracks],
                         [(0,1), (0,2), (1,1), (1,2)])
        self.assertEqual([len(t["clips"]) for t in tracks], [0,0,1,1])

    def test_reject_misidentified_pair_and_duplicate_take(self):
        self.split_session()
        for problem in ("duplicate", "different", "unknown", "mixed", "playlist"):
            with self.subTest(problem=problem):
                bad = deepcopy(self.data)
                channels = bad["elements"]["p"][0]["channel_clips"]
                if problem == "duplicate":
                    channels[1] = channels[0]
                if problem in ("different", "unknown"):
                    leaf = "Other.R.wav" if problem == "different" else "Room.wav"
                    (self.root / leaf).write_bytes((self.root / "Dialog.R.wav").read_bytes())
                    bad["files"][1]["path"] = leaf
                if problem == "mixed":
                    bad["elements"]["p"].append(dict(bad["elements"]["p"][0],
                                                    channel_clips=channels[:1]))
                if problem == "playlist":
                    bad["playlists"]["t"][1]["playlist_id"] = "p"
                path = self.root / f"{problem}.ptbridge"
                publish(bad, path)
                self.convert(path, False, takes=True)

    def test_supplementary_identity_rejects_same_length_substitution(self):
        bound = capture(Fixture(self.ptx), self.ptx, pt, self.root)
        expected = hashlib.sha256(self.media.read_bytes()).hexdigest()
        self.assertEqual(bound["source_media_sha256"], {"f": expected})
        publish(bound,self.snapshot)
        original = self.media.read_bytes()
        self.media.write_bytes(original[:-1] + bytes([original[-1]^1]))
        self.convert(self.ptx, False)
        self.media.write_bytes(original)
        for i,payload in enumerate([None,{},{"f":"malformed"},{"f":expected,"unknown":expected}]):
            bad = dict(bound,source_media_sha256=payload)
            path = self.root / f"missing-{i}.ptbridge"
            publish(bad,path)
            self.convert(path, False)
        self.convert(self.ptx, True, verified=True)
        report=json.loads((self.dest / "Import.json").read_bytes())
        self.assertEqual(list(report["checked_capture_media"].values()),[expected])

    def test_strict_import_rejects_missing_map(self):
        publish(self.data, self.snapshot)
        self.convert(self.snapshot,False,verified=True)
        self.convert(self.ptx,False,takes=True,verified=True)
        self.convert(self.snapshot,True)
        report=json.loads((self.dest/"Import.json").read_bytes())
        self.assertEqual(report["checked_capture_media"],{})
        self.assertIn("no media hashes", str(report["warnings"]))

    def test_require_hashes_flag_cannot_be_misread_as_output_or_source(self):
        publish(self.data, self.snapshot)
        for tail in [[self.snapshot, self.root, "--require-hashes"],
                     [self.snapshot, "--require-hashes", self.dest],
                     ["--require-hashes", "--require-hashes", self.snapshot, self.dest]]:
            result = subprocess.run([CONVERT, *tail], cwd=self.root, timeout=20,
                                    capture_output=True)
            self.assertNotEqual(result.returncode, 0)
            self.assertFalse((self.root / "--require-hashes").exists())
            self.assertFalse(self.dest.exists())

    def test_strict_alternate_verifies_every_selected_id(self):
        data = capture(Fixture(self.ptx), self.ptx, pt, self.root)
        data["files"].append(dict(file_id="alternate",path=r"D:\Media\Spare.wav"))
        data["clips"].append(dict(data["clips"][0], clip_id="spare", file_id="alternate"))
        alt = deepcopy(data["elements"]["p"][0])
        alt["channel_clips"][0]["clip_id"] = "spare"
        data["elements"]["a"] = [alt]
        other = self.root / "Spare.wav"
        other.write_bytes(self.media.read_bytes())
        publish(data,self.snapshot)
        self.convert(self.ptx,False,takes=True,verified=True)
        data["source_media_sha256"]["alternate"]=hashlib.sha256(other.read_bytes()).hexdigest()
        valid=self.root / "bound.ptbridge"
        publish(data, valid)
        self.convert(valid,True,takes=True,verified=True)
        report=json.loads((self.dest/"Import.json").read_bytes())
        self.assertTrue(report["required_original_hashes"])
        self.assertEqual(len(report["checked_capture_media"]),2)

    def test_binding_uses_only_selected_regular_members(self):
        other = self.root / "external"
        other.mkdir()
        with self.assertRaisesRegex(ValueError, "Expected one regular"):
            capture(Fixture(self.ptx), self.ptx, pt, other)
        self.assertTrue(self.media.exists())
        self.assertFalse(self.snapshot.exists())

    def test_reject_mismatch_and_unsafe_boundaries(self):
        self.convert(self.ptx, False)
        publish(self.data, self.snapshot)
        self.ptx.write_bytes(b"unrelated reference")
        self.convert(self.ptx, False)
        for problem in ("rate", "unit", "fade", "offset", "file", "duplicate", "split"):
            with self.subTest(problem=problem):
                bad = deepcopy(self.data)
                event = bad["elements"]["p"][0]
                if problem == "rate":
                    bad["sample_rate"] = 44100
                if problem == "unit":
                    event["start_time"]["time_type"] = "TLType_Ticks"
                if problem == "fade":
                    event["channel_clips"][0]["fade_info"] = {}
                if problem == "offset":
                    bad["clips"][0]["src_end_point"]["position"] = 20
                if problem == "file":
                    bad["files"][0]["path"] = "../other.wav"
                if problem == "duplicate":
                    bad["clips"] *= 2
                if problem == "split":
                    event["channel_clips"] *= 2
                path = self.root / (problem + ".ptbridge")
                publish(bad, path)
                self.convert(path, False)

    def test_sample_marker_transfer(self):
        self.data["session_text"] = ("M A R K E R S  L I S T I N G\n"
                                     "#\tLOCATION\tNAME\tCOMMENTS\n"
                                     "7\t4\tVerse\tCue\n")
        publish(self.data, self.snapshot)
        self.convert(self.ptx, True)
        doc = json.loads((self.dest / "Session.brotools").read_bytes())
        self.assertEqual(doc["locations"], [
            {"number": 7, "start": 4, "name": "Verse", "comments": "Cue"}])

    def test_ambiguous_original(self):
        self.data["files"].append({"file_id": "g", "path": r"D:\Other\Guitar.wav"})
        self.data["clips"].append(dict(self.data["clips"][0], file_id="g", clip_id="d"))
        event = deepcopy(self.data["elements"]["p"][0])
        event["channel_clips"][0]["clip_id"] = "d"
        for key in ("start_time", "play_time", "stop_time", "end_time"):
            event[key]["location"] = str(int(event[key]["location"]) + 3)
        self.data["elements"]["p"].append(event)
        publish(self.data, self.snapshot)
        self.convert(self.ptx, False)
        self.data["files"][-1]["path"] = self.data["files"][0]["path"]
        other = self.root / "matching.ptbridge"
        publish(self.data, other)
        self.convert(other, True)

        # Bind equal names only when the selected folder contains both exact originals.
        other = self.root / "Other" / self.media.name
        other.parent.mkdir()
        contents = self.media.read_bytes()
        changed = contents[:-2] + b"\x00\x40"
        other.write_bytes(changed)
        fixture = Fixture(self.ptx)
        files = fixture.tables[pt.CId_GetFileLocation][1]
        files[0].path = str(self.media)
        files.append(pt.FileLocation(file_id="g", path=str(other)))
        data = capture(fixture, self.ptx, pt, self.root)
        self.assertEqual(data["source_media_subfolders"], {"g": "Other"})
        data["clips"].append(self.data["clips"][-1])
        data["elements"]["a"] = [event]
        nested = self.root / "bound.ptbridge"
        publish(data, nested)
        self.dest = self.root / "takes"
        other.write_bytes(contents)
        self.convert(nested, False, takes=True, verified=True)
        other.write_bytes(changed)
        missing = deepcopy(data)
        del missing["source_media_sha256"]["g"]
        absent = self.root / "missing.ptbridge"
        publish(missing, absent)
        self.convert(absent, False, takes=True, verified=True)
        self.convert(absent, True, verified=True)
        self.dest = self.root / "both"
        self.convert(nested, True, takes=True, verified=True)
        report = json.loads((self.dest / "Import.json").read_bytes())
        self.assertEqual(len(report["checked_capture_media"]), 2)
        self.assertEqual([(self.dest / e["media"]).read_bytes() for e in report["events"]],
                         [contents, changed])

    def test_live_edits_and_unreported_total(self):
        class Unsaved(Fixture):
            def run_command(self, command, request):
                response = super().run_command(command, request)
                if command == pt.CId_GetPlaylistElements:
                    self.tables[command][1][0].start_time.location = "500"
                return response
        with self.assertRaisesRegex(ValueError, "changed"):
            capture(Unsaved(self.ptx), self.ptx, pt)

        class Capped(Fixture):
            def run_command(self, command, request):
                response = super().run_command(command, request)
                response.pop("pagination_response")
                return response if any(response.values()) else {}
        self.assertEqual(capture(Capped(self.ptx), self.ptx, pt), self.data)

    def test_no_hardlinks(self):
        with patch("os.link", side_effect=OSError("unsupported")):
            publish(self.data, self.snapshot)
            self.assertEqual(json.loads(self.snapshot.read_bytes()), self.data)
            with self.assertRaises(FileExistsError):
                publish({}, self.snapshot)
            self.assertEqual(list(self.root.glob("*.ptbridge")), [self.snapshot])
            self.assertEqual(json.loads(self.snapshot.read_bytes()), self.data)
            other = self.root / "other.ptbridge"
            with patch("shutil.copyfileobj", side_effect=OSError("write failed")):
                with self.assertRaisesRegex(OSError, "Intact snapshot"):
                    publish(self.data, other)
            retained, = set(self.root.glob("*.ptbridge")) - {other, self.snapshot}
            self.assertEqual(json.loads(retained.read_bytes()), self.data)

    def test_snapshot_alone_and_clip_mute(self):
        self.ptx.unlink()
        self.data["elements"]["p"][0]["clip_instance_attributes"] = {"is_muted": True}
        publish(self.data, self.snapshot)
        self.convert(self.snapshot, True)
        loaded = json.loads((self.dest / "Session.brotools").read_bytes())
        clip = loaded["tracks"][0]["clips"][0]
        self.assertTrue(clip["muted"])
        self.assertEqual(clip["gain"], 1)
        self.assertEqual(self.read_render(self.dest / "Session.brotools", "mute"), [(0, 0)] * 6)

    def test_repeated_page_and_changed_session(self):
        class Repeating(Fixture):
            def run_command(self, command, request):
                return {"clips": [{"clip_id": "one"}], "pagination_response": {"total": 2}}
        with self.assertRaisesRegex(ValueError, "repeated"):
            pages(Repeating(self.ptx), pt, "GetClipList", "clips")

        class Changing(Fixture):
            def session_name(self):
                self.source.write_bytes(b"changed while reading")
                return "Changed"
        with self.assertRaisesRegex(ValueError, "changed"):
            capture(Changing(self.ptx), self.ptx, pt)
        self.assertFalse(self.snapshot.exists())


if __name__ == "__main__":
    unittest.main()
