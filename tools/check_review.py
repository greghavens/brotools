"""Verify local review coverage against source files and the distributed archive.

This checks byte identity and recorded reviewer metadata. It does not contact
a service or authenticate the origin of a report.
"""
import hashlib
import json
from pathlib import Path
import subprocess
import tarfile


def digest(data):
    return hashlib.sha256(data).hexdigest()


def verify(root, bundle, reports, archive):
    names = subprocess.check_output(
        ["git", "ls-files", "-z", "--cached", "--others", "--exclude-standard"],
        cwd=root,
    ).decode().split("\0")
    workspace = {"brotools/" + path for path in names if path}
    files = {f["path"]: f for f in bundle["files"]}
    if len(files) != len(bundle["files"]) or set(files) != workspace:
        raise ValueError(f"Duplicate or omitted project files: {sorted(workspace ^ set(files))}")
    current = {}
    for report in reports:
        if (report.get("model") != "claude-opus-5-6"
                or report.get("subtype") != "success"
                or report.get("is_error") is not False
                or report.get("stop_reason") != "end_turn"):
            raise ValueError("Incomplete review or unexpected reviewer")
        review = report.get("review", "")
        if not isinstance(review, str) or "{" not in review:
            raise ValueError("Missing structured review")
        body, _ = json.JSONDecoder().raw_decode(review[review.index("{"):])
        scope = body.get("reviewed_files")
        if (not report.get("files") or not isinstance(scope, dict)
                or scope.get("count") != len(report["files"])
                or scope.get("omitted_files") != []
                or not isinstance(body.get("findings"), list)):
            raise ValueError("Missing findings or incomplete file count")
        if "files" in scope and set(scope["files"]) != set(report["files"]):
            raise ValueError("Reviewer reported a different set of files")
        if scope.get("omissions"):
            print("Reviewer limitations ·", scope["omissions"])
        current.update(report["files"])
    expected = bundle["snapshot_sha256"]
    if not reports or reports[-1]["snapshot"] != expected or digest(archive.read_bytes()) != expected:
        raise ValueError("Review chain and source archive do not end at the same snapshot")
    seen = set()
    with tarfile.open(archive) as source:
        for member in source:
            key = member.name
            if key in seen or key not in files or not member.isfile():
                raise ValueError(f"Unexpected archive entry {key}")
            seen.add(key)
            path = root / key.removeprefix("brotools/")
            if path.is_symlink() or path.resolve() != path:
                raise ValueError(f"Indirect source path {key}")
            data = source.extractfile(member).read()
            if (data != path.read_bytes() or data != files[key]["content"].encode()
                    or digest(data) != files[key]["sha256"] or digest(data) != current.get(key)):
                raise ValueError(f"Changed or unreviewed source {key}")
    if seen != workspace:
        raise ValueError(f"Archive missing {sorted(workspace - seen)}")
    return len(seen)


if __name__ == "__main__":
    repo = Path(__file__).resolve().parents[1]
    dist = repo / "target/dist"
    number = verify(repo, json.loads((dist / "brotools-opus-review.json").read_bytes()),
                    json.loads((dist / "opus-5.6-results.json").read_bytes()),
                    dist / "brotools-source.tar.gz")
    print(f"All {number} project files match the archive and Opus 5.6 review records.")
