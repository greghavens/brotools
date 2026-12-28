"""Review evidence must cover the latest version of every original project file."""
from pathlib import Path
import subprocess
import tarfile
import tempfile
import unittest

from check_review import digest, verify


class ReviewCoverage(unittest.TestCase):
    def test_delta_submission_and_unreviewed_changes(self):
        with tempfile.TemporaryDirectory() as work:
            root = Path(work).resolve() / "source"
            root.mkdir()
            subprocess.run(["git", "init", "-q"], cwd=root, check=True)
            archive = root.parent / "project.tar.gz"
            files = []
            with tarfile.open(archive, "w:gz") as tar:
                for name in ("main.rs", "Review notes.md"):
                    file = root / name
                    file.write_bytes(name.encode())
                    key = "brotools/" + name
                    tar.add(file, arcname=key)
                    files.append(dict(path=key, content=name, sha256=digest(name.encode())))
            snapshot = digest(archive.read_bytes())
            current = dict(snapshot_sha256=snapshot, files=files)
            reports = [
                dict(model="claude-opus-5-6", snapshot=snapshot, subtype="success",
                     is_error=False, stop_reason="end_turn",
                     review='{"reviewed_files":{"count":1,"omitted_files":[]},"findings":[]}',
                     files={file["path"]: file["sha256"]}) for file in files
            ]
            self.assertEqual(verify(root, current, reports, archive), 2)
            with self.assertRaises(ValueError):
                verify(root, current, reports[:1], archive)
            with self.assertRaises(ValueError):
                verify(root, current, [dict(reports[0], model="other"), reports[1]], archive)
            for change in (dict(is_error=True), dict(stop_reason="max_tokens"),
                           dict(subtype="error"), dict(review="Request failed"),
                           dict(review='{"reviewed_files":{"count":1},"findings":[]}'),
                           dict(review='{"reviewed_files":{"count":1,"omitted_files":["main.rs"]},"findings":[]}'),
                           dict(review='{"reviewed_files":{"count":0},"findings":[]}')):
                with self.assertRaises(ValueError):
                    verify(root, current, [dict(reports[0], **change), reports[1]], archive)
            (root / "main.rs").write_bytes(b"new content")
            with self.assertRaises(ValueError):
                verify(root, current, reports, archive)
            (root / "unreviewed.rs").touch()
            with self.assertRaises(ValueError):
                verify(root, current, reports, archive)
