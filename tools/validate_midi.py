"""Independent Standard MIDI File writer, round-trip reader and audio check."""
import json
import os
from pathlib import Path
import struct
import subprocess
import tempfile
import unittest
import wave

from mido import MidiFile, MidiTrack, MetaMessage, Message

ROOT = Path(__file__).resolve().parents[1]
BIN = ROOT / "target/release" / ("brotools.exe" if os.name == "nt" else "brotools")


def fixture(path, kind):
    song = MidiFile(type=kind, ticks_per_beat=480)
    tempo = MidiTrack()
    song.tracks.append(tempo)
    tempo.append(MetaMessage("track_name", name="Tempo" if kind else "Clavier"))
    tempo.append(MetaMessage("time_signature", numerator=7, denominator=8))
    tempo.append(MetaMessage("set_tempo", tempo=500000))
    if kind:
        tempo.append(MetaMessage("marker", text="Verse", time=480))
        tempo.append(MetaMessage("set_tempo", tempo=1000000))
        tempo.append(MetaMessage("end_of_track", time=480))
        notes = MidiTrack()
        song.tracks.append(notes)
        notes.append(MetaMessage("track_name", name="Clavier"))
    else:
        notes = tempo
    notes.append(Message("program_change", program=12, channel=3))
    notes.append(Message("pitchwheel", pitch=-14, channel=3))
    notes.append(Message("sysex", data=[0x7D, 12, 18]))
    notes.append(Message("note_on", note=69, channel=3, velocity=96, time=240))
    notes.append(Message("control_change", control=64, value=127, channel=3))
    notes.append(Message("note_on", note=69, channel=3, velocity=0, time=120))
    if kind == 0:
        notes.append(MetaMessage("marker", text="Verse", time=120))
        notes.append(MetaMessage("set_tempo", tempo=1000000))
    notes.append(Message("control_change", control=64, value=0,
                         channel=3, time=360 if kind else 240))
    notes.append(MetaMessage("end_of_track", time=240))
    song.save(path)


def invoke(*args, success=True):
    result = subprocess.run([BIN, *args], capture_output=True, timeout=30)
    if (result.returncode == 0) != success:
        raise AssertionError(result.stderr.decode(errors="replace"))
    return result


def convert(*args):
    subprocess.run([BIN.parent / "examples" / ("convert" + BIN.suffix), *args], check=True, capture_output=True, timeout=30)


def samples(path):
    data = path.read_bytes()
    offset = data.index(b"data") + 8
    return list(struct.iter_unpack("<ff", data[offset:]))


class Interchange(unittest.TestCase):
    def test_import_reload_export_render(self):
        for kind in (0, 1):
            with self.subTest(kind=kind), tempfile.TemporaryDirectory() as temp:
                root = Path(temp)
                source = root / "Piano.MID"
                fixture(source, kind)
                original = source.read_bytes()
                project = root / "portable"
                convert(source, project)
                self.assertEqual(source.read_bytes(), original)
                self.assertEqual((project / "Source.mid").read_bytes(), original)
                info = json.loads((project / "Import.json").read_bytes())
                self.assertEqual(info["markers"], [{"frame": 24000, "tick": 480, "name": "Verse"}])
                self.assertEqual(info["end_frame"], 72000)
                self.assertEqual(info["unmatched_note_events"], 0)
                self.assertEqual(info["zero_frame_notes"], 0)
                self.assertEqual(info["tracks"][-1]["track"], "Clavier")
                self.assertEqual(info["tracks"][-1]["notes"], 1)
                (project / "Source.mid").unlink()
                session = project / "Session.brotools"
                rebuilt = root / "export.mid"
                invoke("export-midi", session, rebuilt)
                invoke("export-midi", session, source, success=False)
                self.assertEqual(source.read_bytes(), original)
                before, after = MidiFile(source), MidiFile(rebuilt)
                self.assertEqual((before.type, before.ticks_per_beat), (after.type, after.ticks_per_beat))
                self.assertEqual(before.tracks, after.tracks)
                out = root / "bounce.wav"
                invoke("render", session, out)
                audio = samples(out)
                self.assertEqual(len(audio), 72000)
                self.assertTrue(all(l == r for l, r in audio))
                self.assertTrue(all(x == 0 for x, _ in audio[:12001] + audio[47999:]))
                # CC64 keeps A4 ringing after physical note-off at frame 18000.
                for start in (13000, 27000):
                    block = [l for l, _ in audio[start:start+12000]]
                    self.assertAlmostEqual(max(block), 0.12 * 96 / 127, places=5)
                    crossings = sum(a <= 0 < b for a, b in zip(block, block[1:]))
                    self.assertAlmostEqual(crossings, 110, delta=1)

    def test_relocated_hybrid_mix(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            source = root / "long.mid"
            song = MidiFile(type=1, ticks_per_beat=960)
            conductor = MidiTrack()
            song.tracks.append(conductor)
            for i in range(32):
                conductor.append(MetaMessage("set_tempo", time=960 if i else 0, tempo=500000 + 100*i))
            for i in range(64):
                track = MidiTrack()
                song.tracks.append(track)
                track.append(MetaMessage("track_name", name=f"Key {i}"))
                for _ in range(512):
                    track.append(Message("note_on", channel=i % 16, note=36+i, velocity=5))
                    track.append(Message("note_off", time=60, channel=i % 16, note=36+i, velocity=1))
            song.save(source)
            project = root / "music.brotools"
            invoke("import-midi", project, source, "48000")
            invoke("export-midi", project, root / "roundtrip.mid")
            self.assertEqual(MidiFile(source).tracks, MidiFile(root / "roundtrip.mid").tracks)
            doc = json.loads(project.read_bytes())
            for track in doc["tracks"]:
                track["gain_points"] = [
                    {"frame": 0, "gain": 0.25}, {"frame": 48000, "gain": 0.5},
                    {"frame": 65000, "gain": 0.0, "step": True}, {"frame": 66000, "gain": 1.0},
                ]
            project.write_text(json.dumps(doc), encoding="utf-8")
            invoke("render", project, root / "music.wav")
            synth = samples(root / "music.wav")
            self.assertEqual(len(synth), 770381)
            self.assertEqual(synth[65000:66000], [(0., 0.)] * 1000)
            self.assertTrue(any(x != 0 for x, _ in synth[66000:]))
            media = root / "bed.wav"
            with wave.open(str(media), "wb") as writer:
                writer.setparams((1, 2, 48000, 0, "NONE", ""))
                writer.writeframes(struct.pack("<h", 4096) * len(synth))
            invoke("import", root / "bed.brotools", media)
            doc["tracks"].extend(json.loads((root / "bed.brotools").read_bytes())["tracks"])
            project.write_text(json.dumps(doc), encoding="utf-8")
            moved = root / "relocated"
            moved.mkdir()
            for item in (project, media):
                item.rename(moved / item.name)
            invoke("render", moved / project.name, root / "hybrid.wav")
            mix = (root / "hybrid.wav").read_bytes()
            payload = mix[mix.index(b"data") + 8:]
            expected = bytearray(len(synth) * 8)
            for i, (left, right) in enumerate(synth):
                struct.pack_into("<ff", expected, i * 8, left + 0.125, right + 0.125)
            self.assertTrue(payload == expected, "relocated mix differs from independent sum")

    def test_project_rate(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            source = root / "source.mid"
            fixture(source, 1)
            for hz in (44100, 48000, 88200, 96000, 176400, 192000):
                project = root / f"{hz}.brotools"
                invoke("import-midi", project, source, str(hz))
                info = invoke("check", project).stdout.decode()
                self.assertIn(f"{hz * 3 // 2} frames at {hz} Hz", info)
                out = root / f"bounce-{hz}.wav"
                invoke("render", project, out)
                audio = samples(out)
                self.assertEqual(len(audio), hz * 3 // 2)
                sounding = [i for i, (x, _) in enumerate(audio) if x != 0]
                self.assertEqual((sounding[0], sounding[-1]), (hz // 4 + 1, hz - 2))


if __name__ == "__main__":
    unittest.main()
