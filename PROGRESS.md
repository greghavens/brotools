# Handoff — 2026-12-28

Goal remains an independently implemented open-source workstation with full functional and feature parity on Linux x64, Windows x64 and macOS ARM64/x64. Preserve every original workstream. No parity percentage has been demonstrated. User chose MIT for original code.

## Current evidence

- All five Phase 1 downloads completed and passed 7-Zip integrity testing. Full-file digests are in research/inventory/packages.csv. The private analysis directory is excluded. No recovered implementation is part of the product.
- Linux release executable now opens a native editor by default. Open, import, transport, non-destructive edits, sample position, fade ramps, real-time track controls, undo/redo, backup saves, bounce and default-input recording are implemented to the limits in README.md.
- Synthetic session text migration creates a self-contained Session.brotools folder. It cannot open binary PTX or infer source trims. Capture an actual authorized export and validate naming, section headers and timing before claiming this path reference validated.
- [Five local media sets](TESTING.md#independent-media-and-workflow-checks) and independent six-rate post-production fixtures cover different aspects of recovery. Original session edits, plug-ins and mixes remain unverified.
- Linux release tests, Clippy and the Xvfb desktop test pass. Cross-target cargo check --workspace --all-targets passes for both Mac targets and Windows MSVC x64. No native Mac or Windows runtime test performed. No physical microphone capture performed.

## Next priorities

1. Obtain licensed reference exports, field-by-field manifests and render comparisons. Compare linked and embedded AAF against actual reference exports and investigate supported API conversion paths, OMF and reference MIDI exports. Keep every unresolved source reference and plug-in setting.
2. Bound session memory, move decoding, peak generation and export to workers, invalidate changed media explicitly, add hashes, relink and recoverable journals. The pool checks file length and modification time, but same-size edits with identical timestamps can still escape detection. The callback skips inactive groups but dense unsorted edits can still require a full traversal. No production deadline guarantees.
3. Qualify capture, synchronize playback and multichannel inputs, calibrate device latency and add punch and loop recording. Add a real routing graph, automation, MIDI devices, plug-in isolation and the rest of ROADMAP.md. Expand native tests, performance monitoring, accessibility, packaging and asset license audits.

Local outputs include target/release/brotools and target/x86_64-pc-windows-gnu/release/brotools.exe. Windows cross-linking succeeded, runtime unverified. The native Mac development bundle script and CI steps have not been run locally. A separate audition project under private/Low Roar Media uses temporary monitor headroom via saved per-track gains. Do not distribute it or include any private input in a source package.

The Linux desktop opened all 73 tracks under Xvfb. Audition.brotools contains separate intact sources with linear gain 0.14165182 to target 0.5 after a measured raw peak of 3.529782. Unity.json is retained for comparison. A private inspection screenshot is in private/audition.png. Previous verification included 13 Rust tests, the Python inventory test, Linux desktop automation, silent ALSA output, full reference summation, strict lint and all requested Rust target checks. No hardware capture or original PTX render comparison was performed.

Run scripts/source-archive.sh to assemble target/dist/brotools-source.tar.gz from an explicit list of original source, documentation and metadata locations. No remote publication performed.


## AAF and playback changes, 2026-12-28

The native importer accepts a documented single-composition AAF subset with linked WAVs or embedded PCM/WAVE. Desktop and CLI share migration, source preservation and reporting. Both text and AAF imports validate in a staging directory before creating a destination. Ten generated AAF compositions matched expected samples after relocation, seven invalid imports were rejected, and an existing project stayed unchanged. Real reference AAF and direct PTX validation remain open. The 73-source BWF comparison passed again after adding the sparse playback index. The new Rust suite has 33 tests including storage validation and arbitrary seek comparisons.

During cache and recording tests, reproduced a stale WAV after replacement. A new compilation now checks the source stamp once per logical path and compares decoded samples on timestamp changes. A changed source blocks new plans and revision saves while the current player retains immutable samples. The writer flushes its WAV header every second and retains its temporary file on write failure. No physical input or power-loss qualification. A standalone block timing probe covers sparse, dense and multitrack edits.

Claude Opus 5.6 reviewed the media cache and recording changes. Its four findings prompted a no-clobber recovery copy independent of media availability, decoded comparisons across metadata-only length changes, path-aware diagnostics, history-aware pool pruning and a live checkpoint read test. The recovery copy does not include audio or history and still needs the original media. Case aliases and volume identity remain open. Recovery copies use absolute media paths if saved elsewhere.

## Opus review and corrections

A first unpinned review resolved to Opus 5.5. Opus 5.6 then reviewed the capture and cache changes and the entire 50-file snapshot with SHA-256 31c73409a7089097d5396b087e1df06edeb02903cb9dd7d8c43be8f4db843c63. Reviews were static, with no tool execution by the reviewer. Only the allowlisted original work was supplied. No private reference materials were sent. The full review reported five issues. Implemented the following changes and ran independent regression tests.

- Allow confirmed discard to exit a dirty session. Exercised a native close request in Xvfb.
- Preflight media before recording. A partial take or failed insertion attempts a single-track recovery session at the original start. Keep the WAV and report the path even if recovery fails.
- Count CPAL xruns, scheduling warnings and automatic route changes independently from fatal faults. Show possible gaps. Native fault injection is pending.
- Re-anchor fades on inspector source range changes. Preserve split anchors on gain changes.
- Reserve ten seconds of capture space up to 1,920,000 frames. A synthetic test fills 1.5 seconds of audio while the consumer is idle. Real slow-disk qualification remains open.

Remaining review concerns include full re-computation of peaks after edits, mono channel interpretation on migration, exact channel-count limits, stale media with matching file stamps, history-only offline paths delaying eviction, backup retention, directory sync, gap repair and UI responsiveness. The reference material provenance and distribution review in RESEARCH.md remains open. No claims of production readiness or parity.

The pinned 5.6 patch review covered 20 files and reported three follow-ups. Trims now move fade edges independently so a split inside a ramp retains its original anchor. Playback warnings are separate from save status. If another file occupies a recording destination, a completed WAV is retained separately and a recovery session references it at its original start. Regression tests include both halves of a split and a destination collision with sample readback.

Opus 5.6 confirmed those three corrections and identified four lower priority cases. Added regression cases for removing inherited ramps and rejecting a trim that would newly cross a split. Transport keeps its own status and warning after playback. Recovery tries numbered filenames if the destination and its first recovery name are both occupied. The collision test verifies both older files and the new take samples.

The final edge-case pass confirmed the four corrections and flagged cross-project playback notices. A successful Open now clears transport messages, a failed Open preserves them, and retained output warnings are labeled separately from recording warnings. Added a session-switch regression test.

## MIDI interchange and editing

Type 0 and 1 interchange, embedded event storage, a shared sample clock, MIDI timeline, editable piano roll and native sine audition are in the workspace. Independent Mido event round trips passed. Bounces at all six target rates matched the expected first and last sounding samples. No instrument equivalence, external device or actual reference MIDI export validation. TESTING.md records the repeatable checks.

## Gain automation, repeat and MIDI review

Claude Opus 5.6 received the 58-file snapshot 388651db593c4bd37237302155cd2fe3a0262e0a16bf2882e007e1798d52efbd and returned five findings. It reviewed source statically and skimmed Cargo.lock. Tests now verify exported release-before-retrigger for note insertion and movement, close handling inside the piano roll and preservation of Unix permission bits on existing projects. Playback polling continues during modal edits. Shared MIDI events implement Eq to avoid repeated comparison of identical buffers. Unequal edited documents and full note repaint can still be expensive. New temporary outputs remain private by design. A seek while draining the last buffer now resumes playback.

Added sample-indexed gain curves for audio and synth tracks, numeric and graphical point editing, undo/redo, a temporary playback loop, hardware fader smoothing and command transitions. Loop and trim tests passed across 1, 17 and 480 frame partitions. Repeated the independent Low Roar BWF comparison after the engine changes. All 17,154,923 stereo frames matched. This does not validate PTX edits or the reference mix. Physical monitor transitions, native Mac and Windows behavior, ACL preservation and very dense projects still need validation.

## Audio setup and follow-up review

The 24-file Opus 5.6 review of the MIDI corrections and automation identified a pan rounding bug. Reproduced a draw changing a saved balance from 0.333 to 0.33 with no user action. The new timeline test preserves both pan and gain. Close confirmation now covers an unapplied gain curve. Added a stable-cycle copy path and a constant-gain audio path. The 50,000-call synthetic probe includes sample-dense gain curves and single-frame loops. See TESTING.md for measurements.

Audio I/O now enumerates on demand, lets the user select CPAL IDs and requests a driver buffer. The Linux device smoke test used silence only. The Rust workspace has 51 passing tests on Linux. All external handoffs exclude reference content. Direct PTX/PTF, reference-app alignment, live overdubs, hardware MIDI, hosted plug-ins, professional routing and the other items in ROADMAP.md remain open.

## Device dialog and AAF validation

The 18-file Opus 5.6 follow-up identified an issue selecting devices from a nested popup. Reproduced it under Xvfb. Moved Audio I/O into a dedicated dialog and verified both selections and the requested block after reopening. An automated egui regression selects both endpoints and the block. The take panel now uses the supplied device description. Explicit play intent keeps seeking functional if another seek lands before an end transition drains. Paused and stopped seeks remain silent.

New independent linked and embedded AAF fixtures cover 32-bit integer PCM and IEEE float WAVE. Reproduced acceptance of a conflicting linked PCM block alignment. The importer now checks PCM descriptor consistency before copying either kind of media. Eighteen successful renders and nine rejection cases passed along with destination protection. Real AAF exports from the source workstation and nontrivial low-bit integer conversion still require qualification.

## Transport handoff and additional stress tests

The ten-file Opus 5.6 review reported three low-priority cases. A desktop seek now publishes its target and generation. Until the callback acknowledges the target, pause and cursor refresh keep that target. A seek arriving after device completion stops at the requested position. The input selector ranks f32, i32 and i16 in that order for equivalent channel layouts and the take panel shows the chosen format. Linked and embedded PCM metadata rejection tests now include 32-bit embedded fixtures. The AAF suite has 18 successful renders, 11 invalid imports and a separate no-replacement check.

A generated 65-track MIDI round trip preserved 32,768 notes. After adding automation and a WAV, relocating the 66-track project and rendering it, all 770,381 stereo frames matched a separate additive comparison. No external timing or instrument equivalence is inferred.

## Session transfer and media recovery

Implemented the optional PTSL reference-host capture, Rust companion and snapshot importer, full-file media identities, portable collection, and exact-content relinking in CLI and desktop. Four offline bridge tests passed using typed py-ptsl messages. A live application is required to validate actual command responses, time semantics, pagination, split audio, track mapping and plugin metadata before claiming reference compatibility. No PTX-only decoder. Original source files and all private media remain outside distribution.

Collected the 73-source Low Roar unity project into temporary storage. Verified every WAV hash with Python hashlib. Renamed and detached one source, recovered to a new directory, relocated the result and removed the temporary source copies. Both rendered WAVs had SHA-256 246c0c8b84e414893a776d47be59b5ac8b4926c7815973ec40e3bc8dfe85a6a8. This validates recovery of this Brotools timeline only. Full hash verification before compilation can stall large control-side edits. Improve caching and move verification off the UI while retaining exact source identity.

## Automatic recovery and transfer audit

Opus 5.6 reviewed all 69 source snapshot files. Addressed five findings with regression cases. AAF and bridge reject different originals sharing a basename. Capture compares two timeline reads, requires a saved-session acknowledgement and retains a live-state warning. Pagination without totals runs to an empty page. Legacy clips can share a verified source. Portable-drive publication falls back to exclusive copy with intact staging on copy failure. Seven offline bridge tests and the AAF suite passed. A reference host with a saved session and real portable media still need qualification.

Added a per-window autosave worker and restart path. 55 Rust tests passed. In Linux Xvfb, forcibly terminated the test editor after an unsaved split, reopened its snapshot, confirmed dirty-close behavior and compared renders and original bytes. A new recording remains under the separate capture recovery protocol.

## Stereo auxiliary routing

Added a validated stereo graph, typed pre/post sends, topological ordering, fixed scratch tiles and undoable desktop routing. 59 Rust tests passed. Xvfb automated adding a bus, routing, undo, redo, save and comparison. All 73 Low Roar unity tracks feeding one auxiliary rendered the identical float WAV SHA-256 recorded above. The render took 10.59 seconds including decoding under concurrent validation. No original routing was available.

Opus 5.6 reviewed the 21-file recovery update. Resolved own-snapshot retirement before replacement, close cleanup after undo or worker failure, portable-drive destination conflicts, and alternate AAF locators for a single source. Linked tests use two URL hints per source while different source mobs with conflicting hints still fail.

## Cached editing and stem delivery

The 25-file Opus routing review found a memory-location query regression, a failed cleanup retry gap and insufficient proof of routing undo. Fixed the query with a marker assertion, retained cleanup ownership on failure and added a close warning. The desktop test now saves and inspects the undone document before redo. MIDI tick deltas are guarded by the engine clock validator.

Bound decoding now uses the same input bytes that passed identity verification. Desktop edits reuse pinned audio and bounded peak tiles. On the private 73-track unity document the first verified decode plus peaks took 10.25 s. Rehash and uncached peaks took 1.34 s and 2.23 s respectively. For 51 cached rebuilds including peak lookup the median was 2.43 ms and maximum 2.90 ms. These are local observations for this project. The optimized static bus render matched the same SHA-256 in 7.57 s. One full input is staged in addition to the decoded session. Long recordings still need streaming.

Implemented print-stems and sample range WAV export via CLI and desktop. 62 Rust tests passed. A four-second selection from sample 3840000 on the Low Roar unity session produced 73 portable stems. Compared every digest and recombined after relocation. Both WAVs matched SHA-256 3ce50d71f0a2c9074f10287f0eb473a5db6f810416ff62f04b520e63c654ec5a.

## Memory locations and project collection

Added native numbered cues, range recall, comments, playback marker insertion, undo and redo. Imported marker tables from sample EDL and bridge text with explicit omissions. Distinct EDL originals cannot silently share a single local WAV. Corrected marker table termination after a test caught a missed sample-rate header. 67 Rust tests passed.

The 22-file Opus follow-up identified four issues. Current project collection now compares copied legacy media against the live pool even if timestamps match. Staging validates one decoded source at a time. Visible waveforms now keep weakly indexed shared tiles across edits, tested with 128 splits. A platform-independent injected sharing failure tests recovery cleanup retry. Native Windows and macOS runs and real reference exports remain outstanding.

## Crossfade editing and validation

Added stereo overlap editing at the cursor and on a full track with linear and equal-power laws. The two new regression tests passed. The editor smoke test now inserts the marker after redo and checks its sample position. Repeated the 73-source collection and renamed-file recovery with source-at-a-time validation. The relocated render still matches the unity hash. Repeating the edit benchmark with the weak tile index yielded a 2.34 ms median across 51 cached rebuilds. Added a source archive and Opus coverage checker and retained the review preference in the working agreement.

Rendered the two crossfade envelopes over the visible waveform and compacted narrow-window toolbar spacing. A synthetic Xvfb test applied equal power with X, saved, then rendered 72,000 stereo frames with a maximum sum-of-squares error of 6.94e-9 or less. The offline restored source test passed all 69 Rust tests.

## Integrated Opus review

Claude Opus 5.6 read the 79-file project and 13-file follow-up. Its review identified undo ordering during live fader changes, unapplied draft close protection and a masked recovery error. Flush the pending fader before history-changing operations. Guard modified clip and note drafts on window close, and report publication and cleanup failures separately. Reapplying a crossfade now rejects continuous split edges to prevent a level jump. Batch validation checks the final pair of ramps after all replacements. The review checker requires explicit successful completion and a structured finding list with file count. The updated workspace passed 73 Rust tests and two local Python utility tests. The graphical crossfade script is part of Linux CI.

## Session-scale regression run

Xvfb opened a temporary desktop project with all 73 hash-bound Low Roar sources feeding a stereo auxiliary. Inserted a cue at frame 8223021, saved a revision, confirmed the backup document and reopened the project. The full WAV still matched the verified unity digest. The ALSA null endpoint played a synthetic project with a submix and pre-fader send. No physical transducer or reference-application mix comparison was involved.

The next Opus 5.6 pass found that an inherited ramp could still cross the opposite edge of a split. Added mirrored tests and reject replacement of those ramps before committing. The crossfade smoke test waits for both shapes in the actual saved file. Review verification now requires an empty machine-readable omitted_files array. 74 Rust tests passed.

## Routed playback timing

The complete Opus 5.6 pass on the 83-file snapshot reported no omitted files or high-severity findings. A separate Linux timing probe then found 20 over-budget calls among 15,000 routed cases, all in the short-loop fader workload. Reused pre-fader source periods and recomputed bus sums and live trims. Regression tests matched one-frame calls for 13 periods. An expanded release run measured zero over-budget calls among 80,000 total, including 30,000 routed calls. The single-frame loop with a moving fader and a 64-frame block took 18.735 microseconds at the 99th percentile in this run. No hardware deadline guarantee follows. All 73 WAVs and 17,154,923 stereo frames also passed the independent media comparison in the prior complete build.

## Independent workflow coverage

Found additional demo, tutorial and Sketch media in the Windows ZIP. Verified 213 WAVs across four distinct sets with separate matching-rate frame-zero sums and 189 usable absolute timestamps. Confirmed 23 out-of-day references and one missing timestamp. No retained media or installer execution. See TESTING.md for denominators and ranges.

Added Media → Inspect WAV / BWF and inspect-wav JSON. Independent generated recordings reproduced an odd RIFF padding failure. Fixed the shared reader, tested header errors and placement rules, and compared six synthetic post-production edits and all 60 rate/format combinations successfully. 77 Linux Rust tests passed after moving header inspection to a worker. Tested the desktop picker on isolated X11 with a generated PCM24 stereo recording. Its recovery snapshot preserved the 2304-frame time reference and 4452-frame length. Original PTX/Sketch timelines, commercial post sessions and Atmos rendering still require separate qualification.

## Take editing and reference transfer

Added editable audio take groups, duplicate, exclusive lane audition and loop-to-main comping with undo. Explicit migrate-takes imports supported alternate audio playlists muted. Main and alternate split stereo events resolve by paired mono filename designation. Added source-to-track mapping to the import report. Linux Rust tests and twelve synthetic bridge tests passed, including alternate relocation and stereo sample comparisons. The native X11 take workflow passed with a generated recording. Live PTSL capture, plug-in states, automation fidelity and native Windows and macOS runtime qualification remain open.

## Bounded recording passes

Opus found that ordinary main-only stereo migration could drop the channel link. Applied take metadata to every named split pair and carried split layout through empty playlists. Added bridge regression checks for both. A comp regression also exposed clip ordering across the selection boundary. The replacement now retains overlap order within each of three chronological regions.

Added Media → Record loop passes. One new recording supplies shared, trimmed audio lanes with automatic capture cutoff and early-stop support. Tested synthetic input with a partial and a full final pass, recovery, exact stereo render and file limits. Hardware synchronization needs physical loopback qualification.

## Stereo timeline and clip state

The Opus follow-up found that direct edits could move one member of a stereo pair independently. Added paired handling for movement, property edits, mute, splitting, deletion and crossfades. A two-source desktop regression checks different source offsets, native mute, deletion and five undo steps. Capture now ignores a late device error after the full frame budget has arrived.

Added reversible native clip mute with U and inspector support. Converted PTSL event mute to the native flag. Tabular session migration reads static dB gain, clip state and explicitly labelled source offsets. Tests cover independent gains, muted restoration, matching IDs, invalid or ambiguous columns and trim bounds. Live host qualification remains open.

## Timeline tools

Added absolute musical grid placement using exact MIDI tempo segments, fixed sample subdivisions, a visible ruler grid and Shift bypass. Added shuffle deletion with overlap refusal. Audio copy, cut, paste at cursor and adjacent duplication reuse bound media. Tested frame placement across a tempo change inside a quarter note, triplet timing, full-width counters, ripple gaps, clip mute and cut/paste with undo. Native sessions still require qualification alongside the reference editor. Full workflow claims remain open.

## Shared tempo editing and native clipboard events

Opus identified clipboard event translation in the native host. Confirmed the egui-winit event conversion in the installed package. Added semantic copy, cut and paste dispatch and a generic clipboard label. Native X11 cut, paste, copy, paste, save and media binding checks passed. Added the desktop test to Linux CI.

The shared tempo editor can insert, update and remove tempo changes by tick in metrical MIDI sessions. Verified sample placement on both sides of a within-beat change, two simultaneous MIDI tracks, export and reload, undo-compatible history and atomic rejection of invalid tempo values and tick deltas. The waveform timeline keeps audio edits sample-locked.

## Native instrument editor

Added per-instrument sine, triangle, square and saw sound settings, cent tuning and amplitude envelopes, editable in the MIDI menu. Notes retain their original tick durations. The control thread prepares bounded shared tables and selects the harmonic ceiling for each note. Added portable project reload, amplitude limits, arbitrary seeks, short blocks, MIDI export and invalid settings checks. Added draft close protection to the tempo editor after review. Physical MIDI input and external instrument hosting remain open.

## AIFF and AIFF-C migration

Added desktop and CLI standalone AIFF migration through the staged session importer. Verified native locations, exact copied original bytes, sample equality in seven generated cases after moving the destination and source removal. Tested refusal of broken metadata and unsupported codec tags. This covers synthetic standalone transfers. AAF and bridge media rules remain as described in COMPATIBILITY.md.

## Captured source identity

Added optional reference-side audio hashes to the saved-session capture tool. The receiving importer checks staged bytes against the companion and retains the verified project-media map in the import report. Tested same-length substitution, incomplete mappings, legacy transfers and a missing file in the explicitly selected recording directory. Opus reviewed the AIFF changes and suggested odd-length mono coverage. The 44.1 kHz signed 8-bit mono case now verifies polarity and trailing silence.

Added an explicit require-hashes policy to both main and alternate playlist migrations. The desktop Media menu and both CLI paths can refuse a missing digest table. A synthetic regression removes that table, checks strict refusal for both commands and verifies the legacy warning. Sixteen bridge tests passed.

Opus found a CLI ambiguity when a misplaced --require-hashes token could become the output directory. Reserved option tokens are now rejected in positional arguments. Added strict alternate success and missing-hash tests and corrected the bridge test count.

## Native PTX sessions and artwork

Added a bounded PTX reader with no companion requirement, inspect-ptx and tools/validate_ptx.py. Migrated all five local sessions: 1,751 clips, 607 fades, 262 recordings, 36 markers and 28 MIDI tracks agreed with the separate reading. Both readers share the same author and field hypotheses, so agreement shows consistent decoding, not reference fidelity. 83 of 87 local documents inspect successfully. The other four are presets with embedded audio after the block list. A two-sample anchor tolerance was needed after two musical crossfades failed to attach. 98 Rust tests cover generated documents, damage, missing audio and substituted audio.

Replaced toolbar text buttons with original icons plus labels. Checked 1250 and 960 pixel widths under Xvfb. X11 scripts no longer delete their temporary folders.

Removed the Migrate button, Media menu entries and migrate commands at the user's direction. **Open** now reads PTX in memory against the original recordings and writes nothing until Save. AAF, text, AIFF and snapshots convert into a new folder beside the source. The validators use the library through `crates/session-import/examples/convert.rs`. Requiring original audio hashes has no application control any more.

Codex Sol (gpt-6.2-sol) reviewed the PTX, artwork, README and packaging work and reported 21 findings. **Status: fixes written, awaiting verification by Codex Sol. This workstream is not complete until Sol confirms them.** Changed: unbounded blocks, MIDI events and fade searches, duplicate media records, case collisions, one-sided crossfades, unchecked arithmetic, nested note lengths, rounded crossfade edges, sub-tick notes, lost tempo maps, missing event flags, repeated tables, partial publication, weak validator checks and installer quoting. Documented rather than fixed: MIDI tempo rounding and unusual interleaved channel choices. The companion folder choice changed with the new Open flow. The stricter validator passes on all five sessions: 1,751 clips, 607 fades, 262 recordings matched by hash, 36 markers and 7,026 notes, plus 6 omitted sub-tick notes. 105 Rust tests pass.

Sol's verification confirmed most fixes and reported 17 further findings. Sixteen were judged valid and changed: structured audio-folder questions, no silent case or stale-file matches, no automatic loss of alternate takes, a visible list of omitted edits, bounded lanes and warnings, inactive fades, uneven stereo pairs, lengthened notes, repeated nested records, single-rename publication, stricter validator matching and WAV through Open. Declined: treating hard links as an attack, since copies are bounded by files the user already has. Sol confirmed 13 of the 17, did not accept the hard-link rejection, and reported further findings. Changed: file identity instead of path, a 64 GiB decoded-audio ceiling, repeated folder choice, bounded and hash-enforcing snapshot opening, separate error kinds for recordings, takes and storage, no recording needed for empty clips, per-kind warning limits, and per-clip edge checks in the validator. Declined: a close prompt for an unedited Pro Tools session, since the original is intact and nothing is lost, and refusing to replace an empty folder created during conversion. In the fourth round Sol accepted both declined items and confirmed four fixes. Four others were only partly fixed and one new gap was found. Changed: hard links on Windows, unreadable recordings and folders, storage errors on staged copies, totals behind the warning limit, exact edge checks in the validator, and alternates with an unusable layout. All five private sessions pass the exact checks. Rounds five and six narrowed this to two items, both changed: a recording that fails while its identity is read during Open now offers another folder, and the validator checks each crossfade half on its own exact sample and rejects any fade without a source. **Status: awaiting Sol's verification of this round.**

## Plug-in engine

Track inserts run ahead of the fader with key inputs, click-free bypass, live controls, gain-reduction metering and delay compensation across sends, key inputs and the master. Ten original processors stand in for Channel Strip, EQ3 1-Band and 7-Band, Dyn3 Compressor, Expander/Gate and De-Esser, D-Verb, Mod Delay III, Lo-Fi and Trim. They are matched by manufacturer and product code. An insert with no stand-in keeps its identity and original state and passes audio. The desktop opens a rack from each track, with undo for every change and live control while playing.

Sol's first review listed 20 findings. All were judged valid except one part of the resume finding: playback started inside a delay tail does not reconstruct what came before, as is usual in a workstation. Changed: state-variable filters that stay stable while moving, constant-time clearing of delay lines, tails and latency rendered after the session end, local audio held for a late key, automation carried with delayed audio through loops, pause keeping echoes, muted keys silent, controls independent of block and loop size, handles bound to one plug-in, overflow containment, limits on rate, memory and timeline, a corrected de-esser crossover and full shelf ranges. The tests then found one more fault: the de-esser could not reach its advertised range.

25 engine tests measure filter slopes, dynamics curves, reverb decay, echo positions, alignment and each finding above. No comparison with the original plug-ins has been made. **Status: awaiting Sol's verification.**
