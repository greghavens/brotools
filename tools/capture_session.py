"""Capture read-only session data from an already open local host session.

Use the optional py-ptsl client in a separate environment on the reference host.
This module does not import the client until capture is explicitly requested.
"""
import argparse
import hashlib
import json
from pathlib import Path
import os
import shutil
import tempfile


def fingerprint(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def pages(client, protocol, method, field, **parameters):
    """Read complete page sets, rejecting repeated or incomplete pages."""
    from google.protobuf.json_format import MessageToDict

    items = []
    limit = 200
    total = None
    seen = set()
    while True:
        request = getattr(protocol, method + "RequestBody")(
            pagination_request=protocol.PaginationRequest(limit=limit, offset=len(items)),
            **parameters,
        )
        payload = MessageToDict(request, preserving_proto_field_name=True,
                                always_print_fields_with_no_presence=True)
        response = client.run_command(getattr(protocol, "CId_" + method), payload)
        if not isinstance(response, dict):
            raise ValueError(f"{method} returned no response")
        info = response.get("pagination_response") or response.get("stats") or {}
        count = int(info["total"]) if "total" in info else None
        if not items:
            total = count
        if total != count or int(info.get("offset", len(items))) != len(items):
            raise ValueError(f"{method} page order or total changed")
        batch = response.get(field)
        if field not in response and total in (None, 0):
            batch = []
        if not isinstance(batch, list) or len(batch) > limit:
            raise ValueError(f"invalid {method} page")
        mark = hashlib.sha256(json.dumps(batch, sort_keys=True).encode()).digest()
        if mark in seen:
            raise ValueError(f"{method} repeated a page")
        seen.add(mark)
        items.extend(batch)
        if len(items) > 1_000_000 or (total is not None and len(items) > total):
            raise ValueError(f"{method} exceeds item count")
        if total is not None and len(items) == total:
            return items
        if total is None and not batch:
            return items
        if not batch:
            raise ValueError(f"{method} ended before its reported total")


def bind_sources(snapshot, audio_folder):
    """Bind flat WAVs and exact original paths one folder below the selected root."""
    audio_folder = audio_folder.absolute()
    origins = {}
    parents = set()
    for record in snapshot["files"]:
        path = record.get("path", "")
        leaf = path.replace(chr(92), "/").rsplit("/", 1)[-1].lower()
        if leaf.endswith((".wav", ".bwf")):
            origins.setdefault(leaf, set()).add(path)
            parents.add(Path(path).parent)

    def recordings(folder):
        table = {}
        for entry in folder.iterdir():
            if (entry.suffix.lower() in (".wav", ".bwf") and not entry.is_symlink()
                    and entry.is_file()):
                table.setdefault(entry.name.lower(), []).append(entry)
        return table

    tables = {audio_folder: recordings(audio_folder)}
    for entry in audio_folder.iterdir():
        if entry in parents and not entry.is_symlink() and not entry.is_junction() and entry.is_dir():
            tables[entry] = recordings(entry)
    hashes = {}
    bound = {}
    subfolders = {}
    for record in snapshot["files"]:
        path = record.get("path", "")
        leaf = path.replace(chr(92), "/").rsplit("/", 1)[-1].lower()
        if leaf not in origins:
            continue
        file_id = record.get("file_id")
        if not file_id or file_id in bound:
            raise ValueError("Invalid file ID while matching WAV sources")
        original = Path(path)
        nested = original.parent.parent == audio_folder and original.parent != audio_folder
        folder = original.parent if nested else audio_folder
        matches = tables.get(folder, {}).get(leaf, [])
        if len(matches) != 1:
            raise ValueError(f"Expected one regular file named {leaf} in the selected folder")
        candidate, = matches
        if (len(origins[leaf]) > 1 or folder != audio_folder) and candidate != original:
            raise ValueError(f"Several original paths use {leaf}. Select their common parent folder.")
        if folder != audio_folder:
            subfolders[file_id] = candidate.parent.name
        if candidate not in hashes:
            before = candidate.stat()
            digest = fingerprint(candidate)
            after = candidate.stat()
            if (before.st_dev, before.st_ino, before.st_size, before.st_mtime_ns) != (
                    after.st_dev, after.st_ino, after.st_size, after.st_mtime_ns):
                raise ValueError(f"Media changed during capture: {leaf}")
            hashes[candidate] = digest
        bound[file_id] = hashes[candidate]
    if not bound:
        raise ValueError("No WAV source IDs for media binding")
    if subfolders:
        snapshot["source_media_subfolders"] = subfolders
    else:
        snapshot.pop("source_media_subfolders", None)
    snapshot["source_media_sha256"] = bound


def capture(engine, source, protocol, audio_folder=None):
    """Use only queries and an in-memory text export, never mutate the session."""
    def identity():
        current = Path(engine.session_path())
        if not current.is_file() or not current.samefile(source):
            raise ValueError("Open the selected session in the source workstation before capturing")
        from google.protobuf.json_format import MessageToDict
        ids = engine.get_session_ids()
        if not isinstance(ids, dict):
            ids = MessageToDict(ids, preserving_proto_field_name=True)
        return (ids, fingerprint(source), engine.session_sample_rate())

    initial = identity()
    ids, digest, rate = initial
    if not rate:
        raise ValueError("No known session sample rate")
    result = dict(schema="brotools.ptsl/1", source_name=source.name,
                  source_sha256=digest, session_ids=ids, sample_rate=rate,
                  name=engine.session_name(), warnings=[])
    result.update(read_tables(engine.client, protocol))
    result["warnings"].append(
        "Live unsaved edits cannot be excluded. The PTX hash identifies the disk file only.")
    for name, read in (
        ("locations", lambda: pages(engine.client, protocol, "GetMemoryLocations", "memory_locations")),
        ("timecode_rate", engine.session_timecode_rate),
        ("start_time", engine.session_start_time),
        ("bit_depth", engine.session_bit_depth),
        ("session_text", lambda: export_text(engine)),
    ):
        try:
            result[name] = read()
            if name == "session_text" and not result[name]:
                raise ValueError("empty text export")
        except (NameError, TypeError, AssertionError):
            raise
        except Exception as exc:
            result["warnings"].append(f"{name} unavailable ({type(exc).__name__})")
    if audio_folder is not None:
        bind_sources(result, audio_folder)
    check = read_tables(engine.client, protocol)
    if any(result[key] != value for key, value in check.items()) or identity() != initial:
        raise ValueError("Session changed during capture. Save edits and capture again.")
    return result


def read_tables(client, protocol):
    result = {}
    tracks = pages(client, protocol, "GetTrackList", "track_list",
                   track_filter_list=[protocol.TrackListInvertibleFilter(filter=protocol.All)])
    result["tracks"] = tracks
    result["files"] = pages(client, protocol, "GetFileLocation", "file_locations",
                            file_filters=[protocol.All_Files])
    result["clips"] = pages(client, protocol, "GetClipList", "clips")
    result["playlists"] = {}
    result["elements"] = {}
    for track in tracks:
        if track.get("type") not in ("AudioTrack", "TT_Audio", "TType_Audio", protocol.TType_Audio):
            continue
        key = track["id"]
        if not key or key in result["playlists"]:
            raise ValueError("Missing or repeated audio track ID")
        lists = pages(client, protocol, "GetTrackPlaylists", "playlists", track_id=key)
        result["playlists"][key] = lists
        for playlist in lists:
            pid = playlist["playlist_id"]
            if not pid:
                raise ValueError("Missing playlist ID")
            if pid not in result["elements"]:
                result["elements"][pid] = pages(
                    client, protocol, "GetPlaylistElements", "elements_list",
                    playlist_id=pid, time_format=protocol.TLType_Samples)
    return result


def export_text(engine):
    builder = engine.export_session_as_text()
    builder.include_track_edls()
    builder.all_tracks()
    builder.include_file_list()
    builder.include_clip_list()
    builder.include_plugin_list()
    builder.include_markers()
    builder.show_crossfades()
    builder.time_type("samples")
    builder.utf8_encoding()
    return builder.export_string()


def publish(snapshot, destination):
    with tempfile.NamedTemporaryFile(dir=destination.parent, suffix=".ptbridge",
                                     delete=False) as staged:
        temporary = Path(staged.name)
    try:
        with temporary.open("w", encoding="utf-8") as stream:
            json.dump(snapshot, stream, indent=2, ensure_ascii=False, allow_nan=False)
            stream.flush()
            os.fsync(stream.fileno())
        if temporary.stat().st_size > 128 * 1024 * 1024:
            raise ValueError("Snapshot exceeds the 128 MiB importer limit")
    except BaseException:
        temporary.unlink(missing_ok=True)
        raise
    try:
        os.link(temporary, destination)
    except FileExistsError:
        temporary.unlink()
        raise
    except OSError:
        # Portable drives may not implement hard links. Never replace an existing file.
        try:
            out = destination.open("xb")
        except FileExistsError:
            temporary.unlink()
            raise
        except OSError as exc:
            raise OSError(f"Cannot create destination. Intact snapshot retained at {temporary}") from exc
        try:
            with out, temporary.open("rb") as src:
                shutil.copyfileobj(src, out)
                out.flush()
                os.fsync(out.fileno())
        except Exception as exc:
            raise OSError(f"Publication failed. Destination may be incomplete. "
                          f"Intact snapshot retained at {temporary}") from exc
    temporary.unlink()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("session", type=Path, help="saved .ptx already open in the source workstation")
    parser.add_argument("--output", type=Path)
    parser.add_argument("--audio-folder", type=Path, help="bind listed WAV files in this folder or its immediate subfolders to their whole-file SHA-256")
    parser.add_argument("--saved", action="store_true", required=True,
                        help="confirm the session was just saved and will remain idle during capture")
    args = parser.parse_args()
    source = args.session.resolve(strict=True)
    target = args.output or source.with_suffix(".ptbridge")
    if source.suffix.lower() != ".ptx" or target.suffix.lower() != ".ptbridge" or target.exists():
        parser.error("Select a saved PTX and a new .ptbridge filename")
    import ptsl
    from ptsl import PTSL_pb2 as protocol
    with ptsl.open_engine(company_name="Bro Tools", application_name="Bro Tools Session Capture") as engine:
        result = capture(engine, source, protocol, args.audio_folder)
    publish(result, target)
    print(f"{target} · {len(result['tracks'])} tracks · {len(result['clips'])} clips")
    for warning in result["warnings"]:
        print(warning)


if __name__ == "__main__":
    main()
