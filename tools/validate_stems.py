"""Read-only consolidation check for a private Bro Tools unity project."""
import argparse
import hashlib
import json
from pathlib import Path
import subprocess
import sys
import tempfile


def compare(project, start, stop):
    exe = Path(__file__).resolve().parents[1] / "target/release" / (
        "brotools.exe" if sys.platform == "win32" else "brotools")
    source = project.read_bytes()
    tracks = json.loads(source)["tracks"]
    assert all("routing" not in t and len(t["clips"]) == 1 for t in tracks)
    with tempfile.TemporaryDirectory() as work:
        folder = Path(work)
        direct = folder / "direct.wav"
        returned = folder / "returned.wav"
        dest = folder / "export"
        moved = folder / "moved"
        args = [str(start), str(stop)]
        subprocess.run([exe, "render", project, direct, *args], check=True)
        subprocess.run([exe, "print-stems", project, dest, *args], check=True)
        dest.rename(moved)
        manifest = json.loads((moved / "Stems.json").read_bytes())
        assert manifest["source_track_indices"] == list(range(len(tracks)))
        assert (manifest["start_frame"], manifest["end_exclusive"]) == (start, stop)
        rebuilt = moved / "Stems.brotools"
        prints = json.loads(rebuilt.read_bytes())["tracks"]
        assert len(prints) == len(tracks)
        for original, track in zip(tracks, prints):
            assert track["name"] == original["name"]
            clip, = track["clips"]
            assert clip["start"] == 0 and clip["frames"] == stop - start
            path = (moved / clip["media"]).resolve()
            assert path.is_relative_to(moved.resolve())
            with path.open("rb") as stream:
                assert clip["sha256"] == hashlib.file_digest(stream, "sha256").hexdigest()
        subprocess.run([exe, "render", rebuilt, returned], check=True)
        with direct.open("rb") as a, returned.open("rb") as b:
            digest = hashlib.file_digest(a, "sha256")
            assert digest.digest() == hashlib.file_digest(b, "sha256").digest()
        assert project.read_bytes() == source
        print(f"{len(prints)} stems · {stop - start} frames · matched {digest.hexdigest()}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("project", type=Path)
    parser.add_argument("start", type=int)
    parser.add_argument("stop", type=int)
    options = parser.parse_args()
    compare(options.project, options.start, options.stop)
