# Feature evidence

Vocabulary — Unresearched, Documented, Specification complete, Implemented, Unit tested, Integration tested, Reference validated, Production ready, Blocked, Unsupported. No feature is certified production ready.

| Capability | Status | Evidence or gap |
|---|---|---|
| Linux desktop, waveform lanes and transport | Integration tested | Xvfb split, undo, redo, revision save and discard-close. ALSA silent playback |
| Sparse block selection | Integration tested | 65,536 ordered regions and a separate unsorted overlapping mix with seeks. Deadline benchmarks pending |
| WAV stems, relative paths and offline render | Integration tested | Mono and stereo, moved project, no replacement of existing exports |
| WAV recovery and valid BWF positions | Reference validated | [Five local media sets](TESTING.md#independent-media-and-workflow-checks). Stereo unity only. No PTX edit or spatial mix claim |
| Batch WAV header inspection | Integration tested | CLI checked against independent parser on 213 WAVs, including 24 unusable timestamps. Linux X11 picker, scan and placement verified via autosave |
| Generated post-production session | Integration tested | Six rates, trim and overlap, gain automation, cue, two auxes, pre/post sends, collected offline playback and seek within a fade |
| Split, linear fades, static gain, balance, mute and history | Integration tested | Synthetic sample and persistence assertions |
| Linear and equal-power crossfades | Integration tested | Batch rejection, split inheritance and Xvfb keyboard application with power checked on all 72,000 frames |
| Drag, numeric trim, monitor solo and output meter | Implemented | Interactive qualification pending |
| Bound media, collection and relinking | Integration tested | Full-file SHA-256, 73-source Low Roar relocation, renamed original and same-stamp substitution checks |
| Legacy cached source change detection | Integration tested | Replacement and restore tests. Length and modification time are insufficient for strong media identity |
| Recovery copy | Integration tested | Saved unsaved edits with detached WAV and verified playback after restoration. No automatic journal |
| Desktop autosave | Integration tested | Linux forced exit after split, unsaved reopen, byte-identical render and original. No power-loss test |
| Backup revision save | Integration tested | Disk conflict and relocation tests. No crash journal |
| Desktop audio device selection | Implemented | Linux scan and explicit output smoke test. Buffer range unit tests. Input selection and actual latency pending |
| Mono/stereo recording | Unit tested | Synthetic ring, overflow, write error, live checkpoint, partial file and recovery position. Hardware pending |
| UTF-8 sample EDL subset | Integration tested | Synthetic whole-file events and loss reports |
| PTX plus exported PTSL companion | Integration tested | Typed synthetic responses, ID and sample mapping, metadata retention, no live reference host test |
| Standalone PTX import | Integration tested | Native reader for version 10+ documents. Five local sessions, 1,751 clips, 607 fades, 7,026 notes, 36 markers and 262 recording hashes agree with a separate Python reading. No reference application or mix comparison. Mixer, automation, inserts, plug-in state and alternate playlists not decoded |
| PTF and earlier session import | Unsupported | Different container generation. No fixtures available |
| Original icons and artwork | Implemented | 101 icons, app icon, splash and plug-in headers in assets/. Toolbar and window icon wired. Remaining artwork unused |
| Original session edits and mix comparisons across workflows | Blocked | Need reference EDL and mix prints |
| Windows and Mac targets | Implemented | Windows GNU cross-linked. Mac ARM64 and Intel plus Windows MSVC type-checked. Native runtime validation pending |
| Phase 1 inventory | Implemented | Completed archive hashes and static metadata. No complete runtime dependency validation |
| AAF audio migration | Integration tested | Independent linked and embedded PCM and WAVE fixtures. Original reference export validation open |
| Standard MIDI files, piano roll and native instrument | Integration tested | Generated type 0 and 1 round trips, tempo changes, pedal, event preservation and sample checks. Host validation pending |
| OMF, video and DAWproject | Documented | Interchange research, no importers |
| Track gain automation | Integration tested | Linear and step curves on audio and MIDI, seek, split, save, bounce and Linux UI. No live automation writing |
| Memory locations and cues | Integration tested | Sample markers from synthetic EDL and bridge text, numbered native markers, saved loop ranges and recall. Live host qualification pending |
| Stereo auxiliary buses and pre/post sends | Integration tested | Nested routing, mute, MIDI, cycles, Linux UI and 73-track unity comparison. No plug-in inserts or latency compensation |
| Master stems and range bounces | Integration tested | Routed and direct WAV comparisons, moved 73-stem selection and portable printed document |
| Loop playback and monitor ramps | Unit tested | Frame boundaries, block independence and retargeting. Device timing validation pending |
| Streaming, general parameter automation, plug-in hosting | Documented | Design only |
| Further instruments, effects, spatial audio, AI, collaboration and control surfaces | Documented | Roadmap only |
| Device model qualification | Unresearched | No certified hardware |

## Audio takes

| Workflow | Status | Evidence |
|---|---|---|
| Alternate audio playlist migration | Integration tested | Synthetic bridge with saved session pairing, muted take, separate offset, source removal, missing take refusal and portable render |
| Split stereo source recovery | Integration tested | Reversed rows, explicit mono channel suffixes, exact left and right audio, malformed pair rejection |
| Native comp editing | Integration tested | Main and alternate persistence, region replacement, linked stereo edits, X11 duplication, audition, save, undo and render |
| Bounded loop recording | Unit tested | Input-only capture with exact pass lengths, partial final pass, shared WAV references and automatic stop. Hardware sync open |
| Clip mute, print trims and static clip gain | Integration tested | Independent sample checks with tabular event offsets and dB, reversible PTSL event mutes, stereo undo and retained source gain |
| Grid placement | Unit tested | Quarter, eighth, eighth triplet, sixteenth, thirty-second and integer sample modes. Tempo change within beat, tie direction and large samples |
| Shuffle removal | Unit tested | Whole selected audio clip, ripple later clips on that track, reject overlaps. Shuffle insert and multi-track ripple remain open |
| Timeline clipboard | Integration tested | Audio references, cut and paste, duplicate with native gain and mute and undo. One clip or linked pair per action |
| Shared MIDI tempo changes | Integration tested | Native clock edit, simultaneous event replacement, two-track timing and MIDI round trip. Continuous tempo ramps pending |
| Native polyphonic synth | Integration tested | Four waveform tables, per-track tuning, envelope, repeatable seek and event-only export. Sample library instruments and dynamic modulation remain open |
| AIFF / AIFF-C source import | Integration tested | Signed PCM, FL32, channel order, cue, relocated output and failure staging. No AIFF export |
| Companion audio identity | Integration tested | Reference-side optional SHA-256, staged WAV verification, missing and changed files rejected. Synthetic snapshots only |
