---
title: Opening sessions from other software
---

# Opening sessions from other software

Choose **Open** and pick the file, or drop it on the window. Brotools converts it as needed. The original is never changed.

## Pro Tools sessions

Pick the .ptx file. Brotools finds the recordings beside it or in its `Audio Files` folder, and asks you for the folder if they are somewhere else. The session opens against those recordings. Nothing is written until you save, and **Save** then creates a Brotools project next to the original. If some edits could not come across, a list appears. **Media → What was left out** shows it again.

Audio clips, stereo pairs, fades, clip mutes, MIDI notes, tempo and markers come across. Levels, pan, automation, sends, inserts, plug-in settings and alternate playlists do not yet. Keep the original session, and compare against a bounce before relying on the result. Tested with sessions saved between 2022 and 2026. PTF and other older formats need one of the exports below.

## AAF, session text and AIFF

These formats hold audio that has to be unpacked or converted, so Brotools creates a new folder next to the file, named after it, and opens the project inside. Import.json in that folder lists anything left out. Session text and snapshots without audio hashes always ask for the audio folder, because a file name alone cannot prove it is the right recording.

- **AAF.** Choose **File → Export → Selected Tracks as OMF/AAF** in the other application. Export one audio composition with embedded audio or linked WAV files at the same sample rate. See the [AAF limits](https://github.com/greghavens/brotools/blob/main/COMPATIBILITY.md#aaf-audio-import).
- **Session text.** Choose **File → Export → Session Info as Text** with English UTF-8, sample positions, track EDLs and the clip list. Supply matching WAVs. Whole-file durations are required unless the table includes an explicit source offset in samples.
- **AIFF and AIFF-C.** The recording opens at frame zero with any valid sample markers.
- **MIDI.** A .mid file opens as instrument tracks.

If trims or channel mapping cannot be supplied, export stems from a common start and import those as audio instead.

## Host snapshots

A snapshot captured on a licensed Mac or Windows host can carry alternate playlists. Install the optional capture dependencies in an isolated Python 3.12 or newer environment, open the saved PTX in the source workstation, stop editing and run the capture tool.

```sh
python -m pip install --only-binary=:all: --no-deps py-ptsl==602.0.1 grpcio==1.76.0 protobuf==7.37.1 typing-extensions==4.16.0
python tools/capture_session.py --saved Song.ptx --audio-folder "Audio Files"
```

Open the resulting Song.ptbridge. Alternate playlists open as muted take lanes. If they cannot be resolved, Brotools asks before opening the main playlists alone. With `--audio-folder` the snapshot also records a SHA-256 for each listed WAV or BWF, and a recording that differs is refused. Snapshots are private and may contain personal paths, track names and other session data. The capture protocol has offline fixture coverage only.
