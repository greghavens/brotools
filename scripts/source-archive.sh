#!/usr/bin/env bash
# Allowlist original sources and documentation. Never recursively package the workspace.
set -euo pipefail
mkdir -p target/dist
python3 - <<'PY'
from pathlib import Path
from tarfile import open as tar_open
files = [Path(name) for name in ("Cargo.toml", "Cargo.lock", "LICENSE", ".gitignore",
                                ".cargo/config.toml", ".github/workflows/ci.yml",
                                ".github/workflows/release.yml")]
files += [Path("README.md"), Path("AGENTS.md")]
# Sessions made by the generator of the importer's tests.
files += [Path("crates/session-import/src/ptx/tests") / name
          for name in ("old-numbers.dat", "lost-numbers.dat", "old-playlist.dat",
                       "old-seconds.dat", "old-share.dat", "old-both.dat",
                       "old-markers.dat", "old-rows.dat")]
for root, patterns in {"crates": ["*.toml","*.rs"], "scripts":["*.sh"], "tools":["*.py"],
                       "packaging":["*.plist","*.sh","*.desktop","*.xml","*.iss","*.ps1","*.txt","AppRun","Containerfile","DS_Store","rust-version"], "docs":["*.html","*.css","*.jpg","*.png","*.webp","*.svg","*.woff2","*.txt",".nojekyll"],
                       "assets":["*.svg","*.png","*.ico","*.json","*.md"]}.items():
    for pattern in patterns:
        files += list(Path(root).rglob(pattern))
dest=Path("target/dist/brotools-source.tar.gz")
with tar_open(dest,"w:gz") as bundle:
    for path in sorted(files):
        if path.is_symlink() or not path.is_file() or path.resolve()!=Path.cwd()/path:
            raise ValueError(path)
        bundle.add(path, arcname=str(Path("brotools")/path), recursive=False)
print(f"{dest} includes {len(files)} files")
PY
