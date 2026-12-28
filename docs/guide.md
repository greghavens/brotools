---
title: Using Brotools
---

# Using Brotools

Everyday editing, recording and mixing.

## Basics

- Choose **Media → Inspect WAV / BWF** for a read-only check of rates, channels, encoding, lengths and embedded time references. Import the whole selection at zero or place every file at its BWF start if all timestamps are usable. Separate mixed rates before import. Files are checked again at import.
- Drop WAV files onto the window or choose **Import WAV** to align tracks at zero. **Spot BWF** uses embedded sample positions and can produce long leading silence.
- Click to seek, press Space to play or pause and Home to rewind. Drag clips to move them. Press B inside a selected clip to split, Delete to remove, or double-click for precise placement, offset, length, gain and fades.
- Mix with track gain, balance, mute and monitor solo. Solo affects monitoring only. Bounce exports the full unmuted mix. Reduce monitor volume before auditioning overlapping unity-gain tracks.
- Use **Audio I/O** to choose a recording input, playback output and requested buffer size. Changes apply when the next stream opens. Refresh the list after connecting devices. Settings are local to the running instance.
- **Record** opens a new take destination. Confirming the filename starts capture from the selected input at the cursor. Space finalizes the file. Playback stops during capture. The writer updates the WAV header each second. On a write failure the status shows the retained file path. A damaged file can require manual recovery. A recoverable partial take or a failed timeline insertion produces a separate `Take.wav.recovery.brotools` session when possible. Open it to inspect the recording at its original frame. Watch the queue peak and xrun warnings. Missing samples are not reconstructed. No input monitoring, latency calibration or synchronized overdub yet.
- Save with Ctrl/Cmd+S. Add Shift for Save As. Ctrl/Cmd+Z undoes and Ctrl/Cmd+Shift+Z redoes. Save As resets edit history. A saved revision keeps the previous JSON in the same directory.
- Open trusted media only. Keep source files unchanged while the project is open. Detected changes can block playback and saves. Use **Recovery copy** before reopening if audio goes offline or changes. This writes your edits to a new .brotools file without copying or validating audio. It leaves the open session and its unsaved status intact. Restore and verify the original media before playback. Full files are decoded to memory. Import, waveform preparation, saves and bounce currently run on the control thread and can stall interaction.

## Edit grid and clipboard

The transport **Slip** menu switches between free placement, a fixed sample step, and musical divisions from quarters to thirty-seconds including eighth-note triplets. Musical positions follow the imported MIDI tempo map. Audio-only sessions use 120 BPM. Click the ruler or drag an audio clip to snap. Hold Shift for a free gesture. Typed inspector positions remain exact.

Enable **Shuffle** in the same menu to close the removed clip duration on its track after Cut or Delete. Overlapping clips block this operation. Automation points and markers stay at their existing timeline positions. The setting persists for the editor window.

Select a clip. Use Ctrl or Command together with C to copy, X to cut, V to paste at the cursor, or D to duplicate immediately after the event. Click an empty part of another audio lane to redirect a paste. The clipboard holds a project-local reference to the source with trims, fades, mute and gain. Overlapping events sum. Split stereo pairs transfer together in left/right order. Opening another session or saving to a new location clears the clipboard.

## Clip mute and stereo edits

Select an audio clip and press U to toggle mute. The inspector also provides a Muted checkbox beside the gain settings. Undo restores the previous value. On linked split pairs, mute, drag, trim, split, deletion and crossfade actions apply to both members in one history entry. A source trim preserves the offset difference between the left and right recordings. Mismatched clip placement blocks linked edits until the session has matching channel rows.

## Crossfades

Overlap two clips on a track, select one and put the cursor in the overlap. Use **Fades** or **X** for equal power and **Shift X** for linear. Add **Alt** to process every overlap on the selected track in one undo step. Crossfades replace the two inner ramps and keep the outer fades and source positions. One-frame, nested and three-way overlaps are rejected. Reduce an overlapping outer ramp before retrying.

## Takes and comping

Open a host snapshot to bring in alternate playlists. Each alternate opens muted beside its main track. Stereo audio can be a matching pair of mono files with .L.wav and .R.wav endings. Check the mapping in Import.json.

Open **T** in an audio track header. **Duplicate as muted take** makes an editable copy sharing the original recordings. **Play this take exclusively in group** unmutes that lane and mutes its siblings. For a comp, enable **Loop** over the desired interval and use **Copy loop to main** on the alternate lane. Gaps within the range replace main audio with silence. The main mixer settings apply to the result. Choose the main lane to hear the edit. Use Undo to restore the previous edit or mute selection. Edits stop transport.

With a clip selected, Shift+T duplicates its lane, T selects its lane and Alt+T copies the loop to main. Split stereo takes change together. Track mute and pan remain individually editable. Verify inactive tracks before auditioning since selecting a take explicitly unmutes it.

## Recording multiple passes

Define the in and exclusive out points in **Loop**, enable repeat, then choose **Media → Record loop passes…**. Set 1 to 128 passes. Choose a new WAV. This records the selected input continuously with playback stopped. Each pass begins at the loop in point on a separate linked take lane. The first pass is audible. Choose **T** on a lane to audition alternatives or build a comp. A single pass gives a fixed-length recording at the in point. Press Space to stop early and keep the shorter last pass.

The capture clock starts at the first delivered input frame. Timing against an external performance requires a reference measurement. The current mode is input only. Monitor through the interface if appropriate. The app checks that the planned recording fits one RIFF WAV. Keep the shared WAV with the project. Regular **Record** uses the cursor and manual stop.

## Automation and loop playback

Click **Automate** below a track fader. Click the graph to add or select points, set the sample position and linear multiplier, and use **Hold to next** for a step. **Apply curve** records one undoable change. The first and last values extend to the edges. Clearing all points restores unity. Audio clips and MIDI voices follow the same automation during playback and bounce.

With playback paused, open **Loop**. Set the in and exclusive out positions in samples or from the cursor, enable repeat and press Space. The ruler highlights the range. A seek outside this range restarts at its beginning. The temporary loop defines selection exports, comp edits and explicit pass recording. Regular recording and full-mix exports ignore it.

## Markers and memory locations

Press **M** at the cursor or during playback to drop a numbered marker. Press **L** or choose **Cues** to rename markers, enter comments or edit sample positions. With Loop enabled choose **+ From loop** to save the range. **Go** commits the list, recalls the cursor, and enables the saved range if present. Recalling a range stops playback. Use **Apply** to commit the list without seeking. MIDI markers are read-only in this window. A marker dropped during playback uses the most recent device cursor reported to the editor.

## MIDI sequence editing

Open **MIDI** to import a Standard MIDI File into an audio project or create a new instrument track. Only one file clock can be imported per project. Click **Piano roll** on a MIDI track. Select a note or an empty grid cell, set channel, key, velocity, start and length in ticks, then apply or insert. Use Done or Escape to return to the timeline. The editor snaps new starts to sixteenths and allows exact tick entry. Save your project to keep both MIDI and audio. Choose **MIDI → Instrument sound…** for sine, triangle, square or saw waves, tuning and amplitude envelope settings per MIDI track. The native synth responds to velocity and sustain. Exporting MIDI retains the other event data. Use audio prints for the original instrument sound.

```sh
brotools import-midi Song.brotools Song.mid 96000
brotools export-midi Song.brotools Revised.mid
```

Opening a .mid file on its own creates a 48 kHz project. Use import-midi to choose a sample rate. Both routes embed events in the project.

## Tempo changes

Choose **MIDI → Edit tempo map…** in a session with a MIDI track. Use **Cursor** for the nearest tick, enter a tempo in beats per minute and apply. Click a listed event to replace or remove it. Every MIDI track and the musical audio grid follow the shared tempo. The editor preserves sample-based audio placement and memory locations. Undo and redo restore the clock with the other edits. Export MIDI to retain the changes in a Standard MIDI File.

Native clipboard shortcuts use the operating system clipboard events. Copy and cut publish the text “Brotools timeline clip”. Brotools holds the actual references in the open editor. Use the edit menu to paste after clearing the system clipboard.

## Route a mix

Open a project and press **R** or choose **Routing**. Name a bus and choose **+ Auxiliary**. Use each strip's Output to feed the bus or Master. Use **+ Send** for a parallel path. Set its linear gain above zero to hear it. Pre sends bypass the source fader, balance and automation. Mute silences the output and sends. Apply to stop playback and commit the graph as one undo step. Control the auxiliary level, pan and automation in its timeline lane. Source solo preserves the auxiliary path. Solo is monitor-only. Disconnect a bus before removing it.

## Deliver mixes and stems

Use **Media → Print master stems** to write a stereo float WAV per direct input to Master, including auxiliary returns. The new folder contains Audio, Stems.json with original sample bounds and source track indices, and Stems.brotools with the printed tracks aligned at frame zero. Upstream tracks are heard through their buses. Mute, automation, pan and gain are printed. Monitor solo is excluded. Keep the editable source session.

Enable Loop to use **Print stems in loop** or **Bounce WAV in loop**. The main Bounce WAV button still prints the whole timeline. CLI ranges use zero-based sample frames and an exclusive end.

```sh
brotools render Song.brotools excerpt.wav 48000 144000
brotools print-stems Song.brotools Prints
brotools print-stems Song.brotools Selection 48000 144000
```

Printing opens one output file per stem. Allow 8 bytes per stereo frame per stem plus headers. Very large exports can exceed the OS open-file limit. Each output must fit a classic RIFF WAV. Direct tracks with overlapping clips may differ at floating-point rounding precision when recombined because their clips are summed into a track first.

## Portable copies and offline recordings

Choose **Media → Collect current project** for a new portable folder with full WAV originals and a snapshot of current edits. **Media → Relink an offline session** works even if the project cannot open. Point it at one directory containing the original WAVs, including renamed files. Recovery requires exact file hashes for missing files. The source remains untouched. Wait for the completion message, then open the new Session.brotools. Media.json records the mapping and can include private paths.

```sh
brotools collect Song.brotools Portable
brotools relink Portable/Session.brotools RestoredAudio Recovered
```

## Recover unsaved edits

The desktop schedules an automatic copy three seconds after the first change in each batch. On restart use **Media → Recover autosave…** and save the recovered document under a new name. Snapshots reference original recordings. They exclude the undo stack, uncommitted dialog edits and in-progress takes. Keep your own media backups. Save or explicit discard retires the active window's copy. Older crash copies stay until you remove them. Find them under Brotools/Recovery in XDG_STATE_HOME (default ~/.local/state), macOS ~/Library/Application Support or Windows LOCALAPPDATA.

For session transfer, pass `--saved` only after saving the open session and leave it idle until capture finishes. The tool compares two reads of the audio timeline. Existing unsaved changes can still differ from the PTX on disk. Check the import report before using the result. Distinct source paths sharing a WAV filename require an unambiguous export.
