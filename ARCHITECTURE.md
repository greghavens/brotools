# System contracts

Independent design, December 2026. The diagram shows the initial engine and future dependencies. See the desktop increment below for current additions.

```mermaid
flowchart LR
 CLI --> Session --> Compiler --> Mixer
 WAV --> Compiler
 Mixer --> Bounce
 Mixer --> CPAL
 UI -.commands.-> Session
 Journal -.replay.-> Session
 MIDI -.timestamps.-> Scheduler
 Scheduler -.events.-> Mixer
 Disk -.pages.-> Mixer
 Mixer -.shared buffers.-> Sandbox
 Hardware -.controls.-> Scheduler
 Session -.snapshots.-> Collaboration
```

Cargo dependency direction is app → session-import → engine → serde/json, hound, tempfile. The app also depends directly on the engine, eframe, rfd, rtrb, hound, serde_json and tempfile. The importer uses cfb and percent-encoding to navigate AAF storage and read locator names. App alone owns CPAL. Future UI, importers and platform adapters depend inward on domain contracts. No platform handles in documents.

## Lifetimes and clocks

1. Control thread opens a versioned document, validates all referenced sources, builds a plan or returns an error before starting a stream. Close by stopping the stream before freeing its plan. Never modify source media.
2. Use integer sample frames, half-open intervals, ordered tracks and clips. At transport seek re-evaluate source offset from absolute position. Pause holds position, stop rewinds, end produces silence. Map musical ticks through the tempo clock and evaluate gain automation at sample positions. Video rates, timestamped device input and other automation targets remain open.
3. Initial graph sums overlapping stereo frames in document order with linear gain, balance and mute into a stereo master. Duplicate mono at unity. No implicit rate conversion. Preserve headroom offline, saturate only at device output. Callback borrows immutable decoded media, owns cursor and writes supplied buffers. Work scales with compiled clip count and block length. No callback I/O, mutex, allocation, logging or graph destruction. Benchmark before setting admission limits.
4. General graph compiler will type channel layouts, reject zero-delay cycles, topologically schedule inserts, pre/post sends, buses and returns, align fan-ins to longest reported latency and assign scratch slots by live intervals. Publish complete revisions at block boundaries through bounded SPSC queues. Retire old revisions on control thread. Keep current plan on overflow. Prefetch disk pages on workers, silence missing pages and count underruns.
5. Recording workers drain timestamped capture rings to new media, report gaps and commit takes only after flush. Editing commands produce reversible revisions. Future save protocol journals operations, checkpoints with atomic replacement and retained backups, replays valid records after crash. Collaboration merges immutable assets by identity and surfaces conflicting edits locally. Network optional.

## Isolation and portability

Scan plug-ins in disposable processes keyed by binary fingerprint and architecture. Negotiate ports, state, parameter IDs, latency and editor embedding through versioned IPC. Workers use sequenced shared-memory blocks with bounded deadlines. Count misses, bypass with visible failure, quarantine repeated crashes, retain opaque state for explicit recovery. Never substitute missing processors. Host AU on macOS only. Native trusted DSP uses the same block/event contract.

Hardware adapters expose stable IDs, clock domains, formats, buffer ranges, channel maps, timestamped streams and disconnect events. On disconnect stop safely and require explicit reroute. Calibrate round-trip delay by loopback. Separate HID reports from control mappings and suppress feedback echoes. See HARDWARE_SUPPORT.md.

Future wgpu view consumes peak tiles and metering snapshots independently of audio. Validate Wayland, Win32 and AppKit window ownership, DPI, accessibility and detached editors. Preserve path case, handle Unicode and platform volume changes via explicit relink. Test offline Linux packages, Flatpak and AppImage feasibility, signed Windows installer and notarized universal Mac bundle including both architectures. No mandatory GPU compute, authentication or network.

## Desktop editing increment

The desktop owns a versioned document, bounded undo/redo snapshots, a media pool and one optional stream. File import validates a candidate before replacing the document. The pool ties decoded samples to one open session. CPU-computed peak summaries feed the GPU timeline. Timeline edits stop playback and compile a new region list sharing the pool. Mixer changes publish both channel coefficients through one atomic word per track. The stream owns the frame clock, publishes position and output peak, and never calls window APIs. Saving a new document rebases media paths. Revision saves verify the last loaded snapshot, preserve it as a backup and replace via a staged file on the same filesystem.

## AAF interchange boundary

Rust reads compound-file metadata and object indexes off the audio thread. Traverse the selected composition in slot and sequence order. Resolve each reference using its mob ID, slot ID, rate and source interval before publishing a playable project. Accept only exact sample mappings. Keep an untouched AAF alongside a human-readable mapping and omissions report. Embedded media may be materialized only into generated local filenames. Resolve external WAVs by unambiguous basename within the selected media directory. Never open a network locator. Unsupported processing or ambiguous audio stops conversion. Independent Python fixtures exercise interchange in tests only.

## Block selection

To keep seeks inexpensive on sparse edits, build an immutable hierarchy over consecutive ranges of the mix plan during compilation. Each node stores the earliest start, latest exclusive stop and the index immediately after its subtree. During rendering walk forward, skip disjoint subtrees and mix candidate leaves in original document order. No sorting, recursion, allocation or state reset on the audio thread. Dense and arbitrarily interleaved timelines can still require a linear visit. Validate summation order and block boundaries independently of timing benchmarks.

## Take recovery and media checks

The capture callback only writes to the preallocated ring and publishes counters. The disk worker checkpoints the WAV header at one-second frame intervals, finalizes and syncs the take before publishing it. On a write or sync failure, retain the unfinished file, identify its path and avoid claiming it is playable. A checkpoint limits stale header length during an ordinary process interruption. It cannot guarantee storage durability during power loss.

A compiled plan owns immutable samples. On the control thread, check size and modification time before reusing a cached source for a new plan. Accept changed stamps after comparing the decoded samples. Before import and capture, evict media unused by the current document and its undo/redo snapshots. If canonicalization fails, retain the pool. Preserve unsaved edits through a separate recovery copy with no media I/O. Retain the old snapshot on conflict. Unbound legacy sources cannot detect same-size changes with preserved timestamps.

## Capture faults

Validate the open session before starting capture. Reserve ten seconds of stereo frames, capped at 1,920,000 frames. Count underrun or overrun notifications, scheduling denials and route changes with atomics. Report the first approximate affected position and queue peak from the control thread. Do not infer missing frame counts or silently repair a gap. Fatal errors stop the stream. If the writer published a partial WAV, or if the session cannot accept the new track, save the take position in a separate single-track recovery session. Never insert an interrupted take as a clean recording.

## Standard MIDI interchange and native instrument

The importer reads one metrical Standard MIDI File timeline. A type 0 file has one stream. Type 1 streams share one clock. Keep the full ordered event list on each track, including meta payloads and opaque system-exclusive bytes, with absolute integer ticks. Serialize once per track and share immutable event vectors across history until an edit. Track IDs for this increment follow document order. Keep the input in Source.mid for folder migrations. Export MIDI tracks through a no-replace temporary file and never transmit imported messages to hardware.

Compile tempo segments in tick order using integer microseconds per quarter note. Carry the common denominator to the final frame conversion and round once. Paired notes use a FIFO per track, channel and key. CC64 defers releases until pedal up or the end of the track. Preserve the physical off event for editing. Report unmatched events. Instrument playback defaults to a sine voice. Audio tracks and MIDI instruments share the same stereo routing and automation controls. No inference of the original instrument, programs or effects. Build a shared lookup table off the callback. Phase follows elapsed frames from each note start, so arbitrary seeks and buffer splits reproduce the same values. Audio and notes enter the same immutable scheduler, monitor controls and offline mix. UI note edits target event identities and reject pairing changes. The MIDI export remains independent of the audio mix.

## Track gain automation

Store an optional sequence of strictly increasing absolute sample positions, linear gain multipliers in [0, 4] and outgoing step flags per track. Empty means unity. Hold the nearest value outside the point range. Compute linear segments directly from integer offsets in f64 and round the value to f32. Use an immutable shared curve in each compiled plan. Seek with one binary search per intersecting region, then advance at most one point per sample. Multiply every voice or audio contribution on its own track before the stereo sum. A split or a seek must produce identical sample values. Static live trim, solo and mute remain independent. Stage point edits on the control thread and commit the curve in one undoable transaction.

## Live monitoring and repeat playback

Enable live trim smoothing only for hardware monitoring. Allocate a ramp per track before the stream starts. Sample each atomic stereo target once per render block and evaluate a 5 ms transition by elapsed output sample across overlapping voices. Retarget from the last delivered gain. Offline rendering uses exact settings. A monitor loop is a half-open frame range within session duration. Split render spans at its exclusive end and reset the timeline to its start. Advance live gains in output time through wraps. Playback seeks outside the range restart at its start. Offline exports ignore monitor loops.

## Audio setup

The application adapter owns host discovery and configuration. Enumerate CPAL endpoints on an explicit setup request in a worker. Pass names, direction flags and opaque IDs back to the control thread. Never probe devices in an audio callback. Treat missing explicit IDs as errors. Resolve the system default only when the user has selected that option. Device and buffer preferences live in the running instance. Recheck direction, channel count, session rate, supported sample format and requested block range before opening each stream. Platform drivers can negotiate a different callback size. Process actual buffer lengths.

Stable loops with a complete cycle already rendered in the current block can repeat those samples without traversing the full graph for every wrap. This requires timeline-deterministic sources. Disable this optimization for stateful processing, live inputs or other non-repeating sources when those nodes are introduced. Re-evaluate ramp state after each partial or complete cycle. Static audio contributions without fades, gain points or fader transitions use a separate constant-gain path.

## Media identity and transferable sessions

Add optional whole-file SHA-256 identities to native clips. Retain support for earlier unhashed sessions. Bind newly migrated AAF and EDL assets after staging. Decode new bound sources from the actual bytes verified, staging one complete source at a time. Recheck disk identities for saves and exports. For desktop audition and edits, reuse a verified immutable snapshot while its size, modification time and expected digest match. A same-stamp substitution remains inaudible in the open document and is detected at revalidation. Visible clips own waveform tiles. The pool retains weak references for reuse across edits without pinning obsolete sample ranges. Open-session collection compares staged unbound audio with the live pool. Validate staged audio one asset at a time before publishing the portable document. Keep all file access outside the audio thread. Preserve source references across ordinary edits and split operations.

Collect into a fresh project directory. Copy complete source files so trims and source-anchored fades remain editable. Use generated relative filenames, consolidate identical payloads and retain the logical-to-physical mapping in a report. Validate the staged document before publishing the session last. Relink missing or changed bound files by identical bytes in a chosen directory, regardless of name. Never assume basename, sample rate or length establish identity. Do not modify original sessions. Make legacy unbound cases explicit. Opening a migrated copy must remain possible with its original volume disconnected.

## Session capture bridge

An optional external capture utility requests only read operations from the local host scripting endpoint. The operator opens a saved session using the reference application. The utility checks the selected source against the running application's session path, acquires the file identity and session identifiers before and after capture, and saves a new UTF-8 .ptbridge snapshot. Preserve complete raw responses for tracks, clip and file IDs, main and alternate playlists, memory locations and session text when available. No session open, close, save, track selection or render commands. Protect against incomplete pagination. Do not access or transmit credentials.

Brotools accepts the snapshot directly, or associates a selected PTX with an adjacent same-stem snapshot by whole-file SHA-256. No reference software is needed on the receiving platform. Resolve source file IDs in a user-selected WAV folder and reject ambiguous mappings. Only reconstruct unambiguous sample timelines. Preserve all original snapshot metadata, warn about non-audio tracks and processing, and validate materialized files before publishing. This route requires reference application qualification before claiming PTX fidelity.

### Automatic recovery

The editor coalesces committed changes for three seconds. At most one worker holds a cloned document for snapshot publication. Later edits schedule another snapshot. The worker validates JSON round trips, rebases relative paths and publishes without replacement in local user state. Only retire the last owned file after a new publication or explicit cleanup. Compare its recorded digest before removal. Retain other windows' files and force Save As on recovery. Process death may lose edits since the last publication. Power-loss durability, journal replay and versioned history remain separate work.

### Stereo bus graph

Preserve the direct stereo sum for legacy sessions. A routed project has per-track optional outputs and sends to named auxiliary buses. Auxiliary strips are tracks without clips or MIDI. Resolve names, validate gains, reject all cycles and compile deterministic topological order before starting audio. Accumulate audio and instrument output into fixed-size per-strip stereo tiles. Emit pre-fader sends before strip gain, pan and automation, post-fader sends after those controls. Mute suppresses both. Route main outputs to a bus or Master. Reuse scratch for arbitrary callback sizes and offline rendering. Support sample-position seeks, loops and gain automation through the same graph. Static route edits recompile on the control thread. Inserts, delay compensation and live graph exchange follow separately.

### Consolidated stereo deliverables

A print worker takes the document and an immutable-audio pool snapshot. Validate source identity, range and output capacity. For a full print or half-open sample selection, run each graph tile once and write a separate float WAV for each path directly entering Master, including returns. Upstream feeds are present in their submix. Retain scheduling order when creating a new zero-based native stem session. Keep original track indices and absolute frame bounds in a manifest. Publish the native document last. A selected mix bounce writes only the requested interval with automation evaluated in original session time.

### Short routed loops during fader changes

For loops no longer than half a routing tile, a complete cycle provides reusable pre-fader source frames. Tiling uses whole periods before the final partial tile. No source receives another bus. Clear every auxiliary between tiles and sum incoming edges afresh. Automation restarts at the loop origin while the trim clock continues through the block. The optimization assumes stateless source evaluation. Revisit this rule before enabling stateful inserts or input monitoring in the graph.

## Pass recording

Compute the total input frame budget before opening the stream from the project clock, loop extent, pass count and input channel width. The sole producer admits a prefix of the final input block and ignores later callbacks. The existing queue carries stereo pairs to the WAV writer. UI polling closes the device and joins the writer. Audio placement accuracy depends on the accepted frame count even during a delayed repaint. Native tracks share the same file identity and address distinct source intervals. Recovery uses the same pass geometry. Each new set receives a fresh group ID at insertion. The current mode stops playback for capture. Monitor return, pre-roll, delay calibration, simultaneous project playback and hardware dropout qualification are outstanding.

## Audio grid

The control-side score retains the tempo segments used for note scheduling. Divide the accumulated integer time at the cursor by the current tempo to find the preceding musical unit. Convert both adjacent musical boundaries using the tempo effective at each boundary. Choose the closest integer sample. The ruler bounds grid painting by pixel density. Clipboard references are cleared on project replacement and save to a new root.


## Native oscillator bank

Plan construction builds one 4096-point table per active shape and harmonic ceiling. The maximum is 22 tables per project, with one sine and seven ceilings each for saw, triangle and square. A fixed-point phase increment determines which harmonics fit below Nyquist. Velocity scales normalized peak amplitude to 0.12. The callback reads immutable tables with a 32-bit phase accumulator and computes the envelope from elapsed frames. Nearest table lookup can introduce imaging. Measure alias rejection across the full range of rates and keys before mastering qualification.
