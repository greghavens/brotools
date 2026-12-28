import hashlib
import sqlite3
import tempfile
import unittest
import zipfile
from pathlib import Path

from inventory import catalog


class InventoryTest(unittest.TestCase):
    def test_prefix_and_links(self):
        with tempfile.TemporaryDirectory() as folder, sqlite3.connect(":memory:") as db:
            root = Path(folder)
            archive = root / "Low_Roar_Demo.abcdefgh.zip.part"
            with zipfile.ZipFile(archive, "w") as z:
                z.writestr("Demo/session.ptx", b"fixture")
                z.writestr("__MACOSX/._session.ptx", b"")
            digest = hashlib.sha256(archive.read_bytes()).hexdigest()
            (root / "HD_Driver_26.11.2_Mac.dmg").touch()
            (root / "personal.zip").touch()
            (root / "Session-Documentation.html").write_text(
                '<a href="https://resources.example.org/example.pdf">Guide</a>')
            catalog(root, db)
            self.assertEqual(db.execute("SELECT count(*) FROM packages").fetchone(), (3,))
            self.assertEqual(db.execute("SELECT sha256 FROM packages WHERE status LIKE 'prefix%'").fetchone(), (digest,))
            self.assertEqual(db.execute("SELECT count(*) FROM components WHERE category='session'").fetchone(), (1,))
            self.assertEqual(db.execute("SELECT count(*) FROM edges WHERE relation='links'").fetchone(), (1,))
            self.assertEqual(hashlib.sha256(archive.read_bytes()).hexdigest(), digest)
