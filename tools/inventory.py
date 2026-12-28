"""Read-only Phase 1 archive catalog. Never run, mount or unpack installers."""
from contextlib import nullcontext
import csv
import hashlib
import re
import sqlite3
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
OUT = ROOT / "research/inventory"
EXT = {"exe":"application", "dll":"library", "dylib":"library", "sys":"driver",
       "pkg":"installer", "msi":"installer", "midnam":"MIDI definitions",
       "ptx":"session", "ptf":"session", "wav":"audio", "wfm":"waveform",
       "pdf":"guide", "xml":"configuration", "tfx":"preset", "aaxplugin":"plugin"}


def inspect(path, kind):
    if kind == "html":
        links = re.findall(r'href="(https://resources\.[a-z0-9.-]+/[^"]+\.pdf)"',
                           path.read_text(errors="replace"), re.I)
        return "link index", [(url, "guide link", None) for url in sorted(set(links))]
    proc = subprocess.run(["7z", "l", "-ba", "-slt", "--", str(path)],
                          capture_output=True, text=True, errors="replace", timeout=300)
    members = []
    for block in proc.stdout.split("\n\n"):
        fields = dict(line.split(" = ", 1) for line in block.splitlines() if " = " in line)
        if "Path" not in fields:
            continue
        name = fields["Path"]
        label = EXT.get(Path(name).suffix.lower()[1:], "resource")
        if name.startswith("__MACOSX/"):
            label = "mac metadata"
        if fields.get("Folder") == "+":
            label = "directory"
        size = fields.get("Size", "")
        members.append((name, label, int(size) if size.isdecimal() else None))
    return ("listed" if proc.returncode == 0 else "incomplete or unreadable"), members


def catalog(downloads, db):
    db.executescript("""
    DROP TABLE IF EXISTS packages;
    DROP TABLE IF EXISTS components;
    CREATE TABLE packages(name TEXT PRIMARY KEY, version, architecture, os, bytes INTEGER,
        sha256, format, category, requirements, status, entries INTEGER);
    CREATE TABLE components(package, path, category, bytes INTEGER);
    DROP VIEW IF EXISTS edges;
    CREATE VIEW edges AS SELECT package AS parent,
        CASE category WHEN 'guide link' THEN 'links' ELSE 'contains' END AS relation,
        path AS child FROM components;
    CREATE INDEX by_path ON components(path);
    CREATE INDEX by_category ON components(category);
    """)
    for p in sorted(downloads.rglob("*")):
        if p.is_symlink() or not p.is_file():
            continue
        name = p.name
        key = re.sub(r'\.[\w-]{8}(?=\.)', '', name.lower()) if name.endswith(".part") else name.lower()
        if not re.search(r'session|workstation|low[ _-]?roar|hd[ _-]?driver', key):
            continue
        kind = Path(key.removesuffix(".part")).suffix[1:]
        if kind not in {"dmg","zip","html","pdf","ptx","ptf","pkg","msi","exe"}:
            continue
        category = ("demo" if "roar" in key else "driver" if "driver" in key else
                    "documentation" if kind in {"pdf","html"} else "application")
        os = "macOS" if "mac" in key else "Windows" if "win" in key else "unspecified"
        version = re.search(r'\d{2,4}\.\d+\.\d+', key)
        size = p.stat().st_size
        partial = key.endswith(".part")
        digest, status, members = None, "empty", []
        if size:
            with tempfile.TemporaryDirectory() as folder, p.open("rb") as source:
                snapshot_needed = partial and kind == "zip"
                target = Path(folder) / ("prefix." + kind) if snapshot_needed else p
                h = hashlib.sha256()
                left = size
                with target.open("xb") if snapshot_needed else nullcontext() as snapshot:
                    while left:
                        chunk = source.read(min(left, 1024**2))
                        if not chunk:
                            raise IOError("file changed during scan")
                        h.update(chunk)
                        if snapshot_needed:
                            snapshot.write(chunk)
                        left -= len(chunk)
                digest = h.hexdigest()
                status, members = inspect(target, kind) if kind in {"zip","dmg","html"} and not (partial and kind == "dmg") else ("hashed", [])
                if partial:
                    status = "prefix only / " + status
                    if kind == "dmg":
                        status, members = "prefix only / awaiting DMG trailer", []
        db.execute("INSERT INTO packages VALUES(?,?,?,?,?,?,?,?,?,?,?)",
                   (name, version[0] if version else "unknown", "unverified", os, size, digest,
                    kind, category, "unverified" if category in {"driver","application"} else "n/a",
                    status, len(members)))
        db.executemany("INSERT INTO components VALUES(?,?,?,?)", [(name,*m) for m in members])


if __name__ == "__main__":
    OUT.mkdir(parents=True, exist_ok=True)
    with sqlite3.connect(OUT/"catalog.sqlite") as db:
        catalog(Path(sys.argv[1]) if len(sys.argv)>1 else Path.home()/"Downloads", db)
        for table, query in [("packages","SELECT * FROM packages ORDER BY name"),
                             ("contents","SELECT package,category,count(*) AS entries FROM components GROUP BY 1,2")]:
            rows = db.execute(query)
            with (OUT/(table+".csv")).open("w",newline="") as f:
                writer = csv.writer(f, lineterminator="\n")
                writer.writerow([col[0] for col in rows.description])
                writer.writerows(rows)
