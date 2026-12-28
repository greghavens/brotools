# Reproducible checks

Provision Rust and ALSA per docs/build.md. Use the lockfile. Linux can run offline once Cargo caches the dependencies.

```sh
cargo fmt --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo build --release --locked
cargo test --workspace --release --locked
python3 -m unittest discover -s tools
python3 tools/validate_generated.py
```

Use 7z for the inventory unit test. The generated test uses NumPy and needs no proprietary download.

## Independent media and workflow checks

Use Python 3.12 with NumPy 2.5.1 as in CI. Run the generated suite by default. It creates ten mono/stereo sources per rate across PCM8/16/24/32 and float32 at 44.1/48/88.2/96/176.4/192 kHz. Signals include transients, silence, swept tones, multitone and seeded noise. Tests include odd RIFF metadata, a 20-hour origin, malformed time positions, mixed rates and missing timestamps.

At each rate a separate synthetic post edit uses overlapping trims, a 65-frame crossfade, cue range, step and linear automation, pre/post sends and two auxiliary returns. Collect and move it, remove generated source paths and check the entire 4096-frame selection plus a 516-frame seek starting within the crossfade against independently computed samples.

Optional local reference pass on the Windows package, without running an installer

```sh
python3 tools/validate_corpus.py "$HOME/Downloads/Reference_Win.zip"
```

The tool accepts local ZIPs containing Audio Files directories. It CRC-checks streamed WAV/BWF members in temporary storage, groups sets by directory, excludes duplicate sets within an archive by whole-file hashes and checks inspector output, media binding and samples against an independent RIFF reader and NumPy f32 sum. Budget scratch space and RAM for the largest set. Keep private content out of source packages.

| Media set | WAVs | Usable timestamps | Frame-zero stereo frames | Timestamped stereo frames |
|---|---:|---:|---:|---:|
| Can’t Get Enough including Intro | 31 | 31 | 4,564,836 | 5,120,034 |
| Stratosphere | 154 | 136 | 7,030,588 | 9,831,140 |
| Go Sketch | 19 | 14 | 1,687,200 | 4,975,165 |
| Tutorial | 9 | 9 | 5,760,000 | 5,760,000 |
| Low Roar, earlier separate ZIP run | 73 | 73 | — | 17,154,923 |

Linux comparisons matched exactly. Frame-zero tests include all sources in separate rate groups. Time-based tests check rejection of invalid batches, then explicitly select usable references. They compare every occupied range, skipping large silent gaps. Stratosphere has 18 out-of-day values. Go Sketch has five out-of-day values including its sole 44.1 kHz file, and one missing reference. All other files use 48 kHz. The two Intro and standard PTX documents share media. Count the duplicate Sketch set once. These measurements cover whole-file stereo recovery. They cannot establish the original clips, edit decisions, mixer, instruments, surround output or Atmos objects.

For a desktop check, start an empty studio and use Media → Inspect WAV / BWF. Select a generated 48 kHz stereo PCM24 recording with a 2304-frame BWF reference and 4452 frames of audio. Choose Spot all by BWF. Verify a single clip at frame 2304 with offset 0 and length 4452 in the autosave. This passed under Linux Xvfb with an isolated GTK portal. Header inspection runs on a worker. Dismissing ignores its result while any outstanding read finishes. Decoding at import still uses the UI thread.

## Optional historical single-source check

Run `python3 tools/inventory.py` separately to refresh the private catalog. For a regression specific to the padded float header use `python3 tools/validate_low_roar.py "$HOME/Downloads/Low_Roar_Demo.zip"` with 7z. Validation streams one fixed member into a temporary directory, checks its expected length and CRC32, imports, reloads, renders and independently compares each channel with the source float samples. It never plays reference media. A changed release needs a separately reviewed fixture identity.

Observed 2026-12-27 on Linux — Mangled Vox print_01.L.wav, CRC32 227FB9C9, mono 48 kHz IEEE float32. All 15,885,474 frames on both output channels compared equal. This checks audio content only. This isolated check does not compare the original master mix or timeline.

Next capture a track/clip manifest from authorized reference exports and compare each stable ID, offset, start, end, source hash and unsupported field. Print dry and processed stems from a common start. Compare without automatic alignment first, record sample lag and residual peak/RMS, and separate dither and nondeterministic effects. Keep source and render media out of Git.

CI is configured for Linux, Windows and two Mac runner architectures. No hosted run has been verified. Verify rustc host triples in logs. No physical device required by tests. Local hardware smoke test used one second of silent stereo PCM24 at 48 kHz via the default output.

Before release measure each backend at 44.1/48/88.2/96/176.4/192 kHz and supported blocks from 16 to 4096. Record driver, device, clock, CPU/GPU, memory, XRUNs, callback distribution, loopback latency, MIDI jitter, streaming throughput, track and plug-in ceilings, automation density, waveform time, save/load time, render speed and soak duration. Exercise impulse, sweep, noise, multitone, silence, transients and licensed recordings. Track phase, loudness, spectral error, distortion and alignment. No performance thresholds certified yet.

## Desktop and migration validation

Run `cargo test --release --workspace --locked`, `cargo build --release --locked` and `scripts/test-desktop.sh`. The Linux smoke test uses Xvfb, xauth, xdotool and Mesa software rendering, a generated silent file and an isolated temporary directory. It checks a real split, undo/redo, saved source offsets and the previous revision. The recording fixture feeds synthetic stereo PCM through the callback queue and forces an overrun. It never opens a microphone.

```sh
python3 tools/validate_bwf.py "$HOME/Downloads/Low_Roar_Demo.zip"
```

Requires Python with NumPy, the local release executable and several GiB of scratch space. Reads and CRC-checks WAV members, imports with spot-bwf, reloads and renders, then independently parses float data and BWF positions. Temporary media is removed. Verified 73 files at 48 kHz, 30 distinct source positions starting at 0, and exact equality for all 17,154,923 stereo frames in archive order. No PTX metadata used. The session text tests use independently generated exports.

Local cross-target checks used a repository-local Rust sysroot and cargo check --workspace --all-targets --locked for x86_64-pc-windows-msvc, aarch64-apple-darwin and x86_64-apple-darwin. These checks do not link native binaries or test devices.

## Local platform builds

Linux x64 release built and launched. Windows x64 release cross-linked using Rust 1.94.0 and the upstream LLVM-MinGW 20261215 UCRT x86_64 Ubuntu 22.04 distribution (download SHA-256 7f4e94c4c3a22644d55d161c15c3c0cb4aae2373a83af87e460bb8c0af7058be). The toolchain lives in ignored .local/mingw. The cross-build script supplies GNU library names for LLVM compiler-rt builtins and static unwind inside that prefix. llvm-readobj verified the PE architecture and import table. Test native Windows launch, device I/O, library compatibility and signing separately. Mac bundle generation in packaging/macos/bundle.sh needs a native runner. It signs for local testing only. It does not notarize.

For a local private audition project with reference media, run `python3 tools/prepare_low_roar.py "$HOME/Downloads/Low_Roar_Demo.zip"` once. Requires the release binary, Python and NumPy. It refuses to replace an existing private/Low Roar Media directory. The project contains 73 WAV tracks and deliberately attenuates every track by the same factor to target a 0.5 sample peak. Keep the private directory out of all packages.

## AAF regression tests

After the release build, install the independent fixture writer into an ignored local directory and run the end-to-end checks. CI is configured to run them on each native platform.

```sh
python3 -m pip install --target .local/aaf-test --only-binary=:all: pyaaf2==1.7.1
PYTHONPATH=.local/aaf-test python3 tools/validate_aaf.py
```

Eighteen synthetic audio assemblies exercise two overlapping tracks, repeated references, a master offset, trims, Unicode names, omitted video, leading and trailing gaps and exact rendered stereo samples after original media removal. Twelve rejection cases cover incorrect PCM block alignment or byte rate, explicit channel selection, invalid bounds, inconsistent lengths, fades, mixed rates, conflicting source locators and missing or mismatched media. A separate case verifies an existing destination stays untouched. No reference application or vendor content is involved.

## Playback block timing

Run `cargo run --locked --release -p brotools-engine --example blocks` for CSV timing data. This generates a temporary 48 kHz mono impulse train and measures 2,000 render calls after 100 warmups per case. Compare sparse seeks across 65,536 regions, 128 overlapping tracks, 64 tracks with 256 edits each, 128 tracks with one gain point per sample, and a one-frame repeat on 128 tracks with stable gains. The over-budget column compares wall time with the block duration. This test shares resident media, excludes stream scheduling and seek setup, and cannot establish hardware latency or underrun rates.

On Linux x86_64 with an AMD Ryzen 9 5900HX, a release run on 2026-12-28 recorded the following 99th percentile times in microseconds. No render call exceeded its duration across the 50,000 measurements. These are CPU-only observations for this synthetic workload.

| Scenario | 16 frames | 64 | 256 | 1024 | 4096 |
|---|---:|---:|---:|---:|---:|
| Sparse | 0.731 | 0.571 | 0.622 | 1.322 | 2.935 |
| Dense | 2.004 | 4.418 | 15.559 | 75.691 | 261.999 |
| Edits | 4.599 | 6.392 | 15.269 | 33.142 | 166.841 |
| Automation | 12.944 | 35.967 | 110.246 | 378.106 | 4982.330 |
| Loop | 1.824 | 1.243 | 2.154 | 1.393 | 2.815 |

### Standard MIDI File checks

After the release build, install Mido inside a local directory and use the independent file writer and reader.

```sh
python3 -m pip install --only-binary=:all: --target .local/midi-test mido==1.3.3
PYTHONPATH=.local/midi-test python3 tools/validate_midi.py
PYTHONPATH=.local/midi-test scripts/test-midi-desktop.sh
```

The first suite checks format 0 and 1 event equality after removing the embedded source copy, note pitch, sustain and render boundaries from 44.1 to 192 kHz. The second uses Linux Xvfb and xdotool to insert a note, undo, redo, save and export. Rust tests cover malformed inputs, unknown payloads, note identity, running status, seek and 2,500 tempo segments.

The MIDI desktop test also requests close while the editor is open, returns to the document, adds a two-point gain curve, exercises history and verifies the saved points. The engine checks split and seek equivalence, step boundaries, block partitions, invalid points, loop wrapping, monitor retargeting with two overlapping sources and full-duration bounce while looping. The output transition test uses synthetic samples. It does not qualify device output.


The AAF generator uses pyaaf2's lower-level source mob and essence APIs for 32-bit sources because its high-level wave reader rejects four-byte samples. The tests use exact binary fractions. Preserve a copy of the original media for any bit-depth conversion.

The headless audio setup test drives both endpoint selectors and the buffer control using the labels actually painted. The transport regression issues a seek one sample before the end, renders a short block and seeks again during the transition. It also checks that explicit pause and stop survive subsequent seeks.

The MIDI suite imports a generated 65-track file containing 32,768 notes, compares re-exported events, applies gain points, adds an independently generated mono WAV, moves the resulting project with its media and compares all 770,381 stereo frames with a separate f32 sum. Embedded 32-bit AAF rejection cases exercise inconsistent block sizes and byte rates in addition to linked-source checks.

## Transfer and relinking

After `cargo build --release --locked --workspace --examples`, install the pinned capture packages in docs/open.md and run `python tools/validate_bridge.py`. Eighteen tests exercise the actual protobuf types and text export builder with synthetic application responses. The fixture PTX contains only known test bytes for file association. Cases cover capped pagination with and without totals, live timeline drift, filesystems without hard links, conflicting original paths, capture consistency, non-replacement, unavailable and mismatched companions, sample units, source bounds, fades, split channel rejection, metadata retention, mute and exact render after source removal. No licensed host was used.

For the media recovery test use private copies. Collect the 73-track Unity.json session, compare every stored SHA-256 with an independent file hash, move one recording to an outside folder under a changed name, confirm validation fails, and relink from that folder. Move the recovered folder again and remove the temporary copies. Compare a fresh render with the original unity render, leaving the source archive and original audition session untouched.

Run scripts/test-recovery.sh after building release on Linux. Xvfb isolates state and display. The test waits for publication after splitting, kills the test editor, reopens the copy, verifies the unsaved-close dialog, discards the new window and compares source bytes and renders. Separately test changed snapshots and simultaneous windows. This does not simulate power loss.

Run scripts/test-routing.sh on Linux for adding an auxiliary, changing output, undo, redo, revision save and comparison against the original WAV bounce. Engine tests exercise nested buses out of order, pre and post taps, mute independent of gain zero, malformed and cyclic graphs, gain curves, single-frame loops, and MIDI playback crossing 128-frame scratch tiles. For Low Roar, make a private copy of the BWF Unity document, direct all tracks to a single new unity auxiliary and compare the resulting float WAV to the unmodified project.

Run `python3 tools/validate_stems.py "private/Low Roar Media/Unity.json" 3840000 4032000` after the release build for an isolated 73-stem selection round trip. The test reopens a moved export, checks the manifest, WAV identities, original names, offsets and lengths, and compares the WAV hashes. The Rust suite also exercises routed master returns, gain curves, pre-fader sends, nonzero range starts, final partial tiles and source removal.

For read-only control-side timings use `cargo run --release --locked -p brotools-engine --example profile_edits -- PROJECT`. The benchmark binds identities in memory, times verified decoding and peaks, separate revalidation and uncached peak calculation, then 51 unchanged snapshot rebuilds. This excludes GUI paint, driver latency and callback deadlines.

The sample-marker tests cover marker tables before and after track listings, preservation of the complete source, musical references paired with integer positions, duplicate numbers, timecode rejection and a companion export. Test native list commit, undo, redo, loop and cursor recall, and M at the cursor during the Linux desktop smoke test. Test all 128 waveform intervals from one source for cache reuse while visible and release after removal. A collection test replaces a legacy WAV, restores its timestamp and checks the live pool still prevents substitution.

For a local source handoff, run `python3 tools/check_review.py` after generating target/dist. It checks all original workspace paths reported by Git, archive contents, per-file digests, the last snapshot hash and the recorded review model. This is a consistency check. It does not authenticate an external reviewer.

Crossfade tests cover complementary squared levels, exact endpoints, unsorted overlaps, shape persistence, a split inside the fade, and whole-command rejection on invalid overlaps.

Run scripts/test-crossfade.sh in Linux X11 CI. The fixture overlaps two orthogonal constant channels for 24,000 frames. Apply X, save, inspect both fade laws, render and check the sum of channel squares against 0.0625 at every frame with absolute tolerance 1e-8.

The coverage tool also requires end_turn, successful completion, an explicit false error flag and a parseable findings array with matching reviewed file count. Tests deliberately present failed, truncated, empty, changed and partial records. Inspect the substantive findings separately. A check passing does not certify product correctness.

Review records must contain reviewed_files.omitted_files as an explicit empty list. Free-form qualifications appear in the checker output and need human assessment. The reviewer reads source statically. Local builds, test runs and comparisons supply separate evidence.

The blocks example now includes three routed workloads. Each uses 128 source tracks plus Main, a pre-fader cue and a post-fader return. The tracks column counts sources. Exercise static tracks, automation at each frame and single-frame repetition with a live trim target alternating between 0.25 and 0.75. There are 80,000 measured calls across all eight cases. Compare short routed loops sample by sample at periods 1, 2, 3, 4, 5, 7, 15, 31, 42, 63, 64, 65 and 129 frames. Include a partial first cycle, live mute, retriggered balance ramps, pre-fader sends, nested returns, and automation on both sources and buses.

## Playlist and comp checks

Run `PYTHONPATH=.local/ptsl-env python3 tools/validate_bridge.py` after building the release executable. The generated capture tests include a named alternate with an independent placement, a missing alternate source, reversed split stereo channels, unpaired channels, and duplicate playlist identities. Compare all rendered samples after removing generated originals. Run `scripts/test-takes.sh` in the Linux X11 test environment for keyboard duplication, audition, undo, persistence and a unity comparison. Rust tests exercise mono and paired comp replacement and reject a second-channel failure without changing the document.

The capture queue test injects synthetic interleaved samples spanning a pass boundary inside a device block. Check exact frame count, recovery placement, lane isolation and channel values for three full passes and an early stop partway through the second. Test zero lengths, invalid counts, multiplication overflow and RIFF output limits. Repeat on physical inputs with independent loopback timing before claiming synchronized overdubs.

The desktop linked-channel test moves a mono pair together, trims two different source offsets, splits, mutes and deletes a pair, then walks back all five actions. The session text fixtures render an explicitly trimmed muted event and a boosted event from the same recording, then restore the quiet event. Invalid gain units, duplicates, invalid numeric fields and out-of-bounds trims must leave the destination absent.

The edit-grid tests use a mid-beat tempo change to distinguish time-distance rounding from tick rounding. A sample-grid tie moves forward. Large frame values stay bounded. The timeline clipboard test removes the final timeline event, immediately pastes at its previous position, duplicates, checks the media identity and restores the prior state. Shuffle tests include unsorted edits, a preexisting gap and overlap refusal.

Run scripts/test-clipboard.sh after a release build under Linux with Xvfb. This exercises native clipboard translation and project persistence. The two-track tempo migration test verifies a change at tick 240 on a 480 PPQ clock, checks note ends at sample 36000, rejects invalid counts without changing the document and exports a second MIDI file for re-import.

Native patch integration uses a generated sustained note. Save and reopen each waveform, compare the complete output with 19-frame blocks beginning at four different seeks, and check stereo equality and the single-voice peak. Export and compare the original MIDI performance with the default patch. A sustain value above 100 percent must fail session preparation.

AIFF migration checks use independently encoded integer and float samples. Exercises include odd unknown chunks, audio before common data, a nonzero sound offset, a Pascal marker label, polarity, portable relocation, source removal and frame equality. Altered chunk sizes, marker positions, compression IDs and nonfinite samples must fail before publication.

Bridge capture regression tests include a source with identical name, rate, channel count, duration and size but one changed sample byte. Verify failure, absence of a published destination, refusal of malformed and incomplete hash maps, and successful transfer after restoring the original. AIFF tests also exercise an odd three-frame signed mono recording at 44.1 kHz with a padded SSND.

Strict bridge tests exercise the converter harness with and without --takes under --require-hashes, then ordinary compatibility mode with the same legacy transfer. Check that the two refusals leave the destination absent and that the compatibility report records the missing source hash table.

The reserved --require-hashes option is recognized before the positional arguments. Test misplaced and duplicate options with the process working directory isolated in a temporary folder. Strict alternate selection must fail with an absent file ID and succeed after both source identities are supplied.

## PTX reader

Generated documents run in `cargo test -p brotools-session-import`. With a private session, convert it with the developer harness and compare with the separate reader:

```sh
target/release/examples/convert Song.ptx "Audio Files" NewSession
python3 tools/validate_ptx.py Song.ptx NewSession "Audio Files"
```

The validator checks clip placement, mutes, both halves of every crossfade, each note, marker positions and the content hash of every recording. It prints counts only. Use a new output folder for every run.
