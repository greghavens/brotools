# Session compatibility

## Native JSON v1

UTF-8 object with integer version 1, positive u32 sample_rate in Hz and ordered tracks. Each track contains name, linear gain, balance from −1 to 1, boolean mute and ordered clips. Each clip has media (relative to document or absolute), start, offset, frames and linear gain. Times are unsigned 64-bit frames. Playback covers [start, start + frames) from source offset. Length must be positive. Balance attenuates the opposite side linearly. Negative gains invert polarity. Overlaps sum. Unknown fields and versions fail closed. See the [serializer](crates/engine/src/lib.rs). New files use .brotools, with the same JSON encoding as the legacy .json extension. Save As creates a new document after media validation. Revision Save checks the previous version and retains an adjacent backup. Clips optionally carry source-anchored linear fades with first, end (exclusive), fade_in and fade_out in frames. Omitting fades preserves unity. Split retains the source anchor so mid-ramp sample values remain identical. Future revisions need explicit migration and opaque extensions. Recovery copy writes a new metadata-only document even with missing sources. Relative paths are rooted in the original project folder when written elsewhere. Restore and verify audio before use. No incremental saves or journal yet. Concurrent writers still need file coordination.

## Recovery matrix

| Information | WAV stem import today | Future evidence needed |
|---|---|---|
| Track names, types and order | Filename stem, audio, argument order | Compare exported track list and IDs |
| Audio references | Relative under project, otherwise absolute | Hash media and test moved volumes |
| Clip boundaries, placement | Whole file at frame zero, or BWF absolute position with Spot BWF | Exported edit list with handles, offsets and common origin |
| Clip gain, fades, crossfades | Unity, no fades. Printed effects remain baked in | Compare gain envelopes and transition curves |
| Playlists, alternate takes | Absent | Separate playlist exports |
| MIDI regions, events, tempo maps, time signatures | Absent | SMF plus track manifest and tick mapping |
| Rate and bit depth | Exact rate required, source format decoded to f32. No depth field persisted | Check original formats and quantization |
| Markers, memory locations, timecode | Absent, BWF sample count used only in Spot BWF | Timebase and drop-frame test cases |
| Routing, buses, sends, inserts | Direct stereo sum | Full signal path export |
| Pan, volume automation | Center balance and static unity gain | Pan law and sample-indexed automation comparison |
| Plug-in assignments, settings, virtual instruments | No metadata input. Preserve original session and prints separately | Versioned IDs, opaque state and explicit missing processor reports |
| Mix groups, folder tracks, colors | Absent | Hierarchy and membership export |
| Video references | Absent | Picture IDs, frame rates, sync offsets |

## Migration choices

- **Audio fidelity** covers independent comparisons across five local media sets with different encodings and separate generated tests at six sample rates. See [the validation matrix](TESTING.md#independent-media-and-workflow-checks) for the exact scope. WAV input covers matching-rate mono/stereo PCM or IEEE float supported by the decoder. A padded tag 3 exception is tested. Keep originals for metadata. BWF support reads the bext time reference. No AIFF, RF64 or other BWF metadata import.
- **Timeline fidelity** is tested on synthetic native edits. For interchange, export consolidated stems or committed tracks from a common origin with identical rates, tails and documented processing. Loose Audio Files entries cannot establish placement.
- **Structural fidelity** includes supplied stem order and the text EDL and AAF subsets below. OMF conversion and DAWproject remain pending.
- **Parameter fidelity** requires authorized exports and per-field comparisons. Do not infer controls from rendered audio.
- **Complete editability** is unverified. PTX decoding is partial, as listed under Native PTX reading. PTF and legacy session decoding remain unavailable. Keep the source, request a vendor-supported export from a licensed reference environment, and report unsupported data with each conversion. No automatic replacement of processors.

## Session text migration contract

Accept an English UTF-8 tab-separated export with SAMPLE RATE, TRACK NAME and track EDL headers CLIP NAME (or REGION NAME), START TIME, END TIME and DURATION. Positions must be unsigned integer samples. Match whole events by clip-list source or clip name to a unique WAV filename or stem in a user-selected directory. Reject rate mismatches, ambiguous filenames, unsupported channel rows, unknown event states, missing prints, inconsistent durations and ambiguous source trims. Resolved input references never traverse outside the selected media directory. Track order and names, straightforward track mute state and event positions are carried over. Unrecognized metadata is retained in the original export only. Import.json records mappings, source lines and limitations. No inferred playlists, processor settings, crossfade parameters or timestamp-to-trim conversion. The export and report may contain private path information.

Spot BWF follows the [EBU Tech 3285 time reference definition](https://tech.ebu.ch/files/live/sites/tech/files/shared/tech/tech3285.pdf#page=11). Absolute positions assume a common day and clock. Midnight wrap and cross-device drift are unresolved. A zero value is accepted. The importer rejects absent, duplicate, truncated or out-of-day time references.

## AAF audio import

Choose one composition with little-endian structured storage. Timeline sound slots must have zero origin and a common integral sample edit rate equal to the source rate. Ordered sequences of source clips and fillers, or a single clip, are supported. References may point directly to a file source or pass through one master clip. Source offsets are added in samples. Non-audio slots are listed as omitted. The native optional `minimum_frames` field preserves trailing silence. Older files without this field still end at the last clip. Earlier strict v1 applications reject documents containing optional fields they do not recognize. Retain the originals when testing newer builds.

External locators resolve to one matching WAV basename inside the selected folder. Paths and URLs are never followed. Exact duration, rate, channel count and bit depth are checked against the descriptor. Identical metadata cannot establish content identity. Check the media against the original before relying on the transfer. Embedded audio is copied from RIFF WAVE essence or wrapped as WAV from uncompressed integer PCM. PCM descriptors must match the byte rate and block alignment and carry no compression field. Independent fixtures cover linked and embedded 16-, 24- and 32-bit integer PCM in mono and stereo, plus stereo 16-bit and mono or stereo 32-bit IEEE float RIFF. The mix engine rounds to f32. These checks do not establish bit-perfect preservation of every possible 32-bit integer value after mixing.

The original AAF, copied media, source mob identifiers, clip intervals, limitations and warnings stay with the new session. Gain defaults to unity. Mono slots feed both outputs, and the import report warns about split stereo pairs. A physical track number alone does not establish pan. Mix, plug-in parameters, automation, timecode and markers remain in the source only. Audio operations such as transitions, explicit channel mappings, nonzero clip fades, nested compositions and rate conversion require an alternate export. Import stops on unsupported audio operations. A successful conversion does not imply the source mix was recovered. No reference AAF has been tested.

## Standard MIDI File interchange

Type 0 and synchronous type 1, metrical division 1–32767 ticks per quarter. Reject SMPTE division, type 2, missing track ends, unexpected chunks, overlong deltas, more than a million input events or inputs above 64 MiB. Each dedicated MIDI track in native v1 has empty clips and an optional `midi` object with format, ppq and ordered events. Each event records absolute tick, status byte, optional meta type and data byte array. All MIDI tracks share format and division. Adding a second MIDI track changes type 0 to type 1. Older audio projects need no migration. Older readers reject projects with MIDI fields.

| Aspect | Supported scope |
|---|---|
| Audio | Native polyphonic wavetable instrument, velocity, per-track channel sustain and static mixer. Original instruments, pedal sharing between tracks and expression are unavailable |
| Timeline | Tempo events, default 500000 µs per quarter, markers and cues, round once to nearest sample. Time signatures survive export. Editor grid shows quarter notes with fixed four-beat accents |
| Structure | Ordered tracks, names and end ticks. No original clip group, playlist, routing, timecode offset or region structure inferred |
| Parameters | Preserve event order, channel messages, system-exclusive bytes and meta payloads. No transmission to devices. Running status encoding can change. Export excludes audio and mixer controls |
| Editing | Paired notes by FIFO within track, channel and key. Unmatched notes are preserved and left read-only. Report unmatched events and zero-frame notes on migration. No tempo or controller editor yet |

Use an authorized MIDI export alongside a common-origin print or AAF. Confirm first beat, tempo changes, pre-roll and instrument timing against the reference before mixing. MIDI exports from the reference host still need verification.

## Native gain curves

An optional track `gain_points` array in v1 holds objects with a u64 `frame`, a linear `gain` from 0 to 4 and an optional boolean `step` (default false). Sample positions must increase strictly. The curve multiplies the static gain independently of clip placement. It holds the first and last values outside the defined interval. Empty or omitted means unity. Older readers reject this field. Automation from host sessions is still unavailable. MIDI export contains no native gain curve.

## PTX companion interchange

A saved PTX is associated with a versioned JSON snapshot by matching its complete SHA-256. The importer can instead consume the snapshot independently. Capture depends on an authorized running reference host with the required query commands. A PTX without an adjacent companion now uses the native reader described below. An adjacent .ptbridge stays authoritative. Standalone PTF and legacy import are unsupported. The hash identifies the saved disk file. It cannot detect simultaneous unsaved changes to the open session.

The optional capture tool stores track, file and clip rows, playlists by track ID, playlist elements by playlist ID, session identifiers and available supplementary data. The original snapshot survives byte-for-byte in Source.ptbridge. Session text can contain plug-in and marker information. Incomplete supplementary queries are reported. Main audio playlists in samples map to mono or interleaved stereo WAVs by unique local basename. Conflicting original paths for one basename stop bridge and AAF import. The selected audio folder must contain the correct sources. An equal-length substitute can pass the initial format checks. Supplied directories and URLs inside the transfer do not direct filesystem access.

Clip durations and source offsets must agree across all available sample fields. Muted events retain an independent native clip mute flag. Muted and known inactive tracks are silenced. Other track types, unselected alternate playlists, automation and original processing remain reference metadata. Source groups, ambiguous channel assignments, crossfades, conflicting source offsets and playback boundaries, or negative starts require a different export. Validate timing and mix against reference prints. No live host scripting connection has been qualified.

## Media binding

A native clip can include a lowercase 64-character sha256 of the complete WAV. Imported WAVs, newly captured audio and migrated AAF, text and PTSL tracks carry this identity. All known identities at the same logical path must agree. A known hash also constrains legacy clips at that path. Earlier unbound sessions load as before. Collection assigns hashes to the current copies of reachable legacy assets. Restore disconnected legacy volumes before collection. A bound file whose metadata alone changed requires the exact original for relinking. The explicit search scans regular WAV and BWF files in one directory. No inferred matches or recursion. Collect copies the full asset, retains trims and fades, deduplicates byte-identical files, publishes the session last and leaves the input project unchanged. Keep original interchange exports and reports separately when transferring a collected folder.

### Stereo routing in native version 1

The optional track object `routing` contains `auxiliary` (default false), `output` (null or absent means Master) and `sends` (default empty). Each send requires `bus`, `gain` from 0 to 4 and boolean `pre_fader`. Auxiliary names are unique case-sensitive identifiers. Master is reserved. No clips or MIDI on an auxiliary. Routes and sends can target other auxiliaries. Invalid names and cycles fail preparation. Direct tracks omit this object. Older builds with strict schemas will reject sessions with routing. Existing AAF and PT imports do not infer buses from the reference mix.

### Memory locations

Native v1 can store a locations array. Each item has a unique positive u32 number, nonempty name, u64 start sample, optional exclusive end after start, and optional comments. They do not change session duration. Locations beyond the available timeline are retained. A standalone sample EDL or bridge session_text may supply a tab-separated marker listing. Import numeric LOCATION as a sample only in these sample-based exports. Ignore musical TIME REFERENCE when placing the fixed cue. Unsupported marker rows and duplicate numbers are reported with line numbers. Structured PTSL memory-location rows stay in Source.ptbridge because start_time alone does not specify units. No inference of bar/beat, track ruler or timecode behavior.

Fades may include in_shape and out_shape. Omitted shapes and linear use a straight amplitude ramp. Equal power uses equal_power and the square root of the normalized ramp. Fade positions are in source frames so a split can retain either shape. The two-clip command operates on existing overlaps. It does not infer missing handles or reconstruct reference application fades.

## WAV inspection

`inspect-wav WAV...` writes one JSON record per input in selection order under `files`, plus sorted distinct `rates`. Success means the report was produced. Check each `audio_error` for header issues and require a non-null `spot_frame` for BWF placement. Zero is a valid frame. `spot_error` gives the reason for timing rejection when the WAV format could be read. Use one rate for all files and match the open session. Inspection reads headers only. Import decodes audio and binds media independently. A partial chunk after an intact audio payload can allow frame-zero recovery while preventing a complete time reference scan. Declared RIFF sizes beyond the file length are rejected. Keep JSON containing local paths private.

## Audio takes and split stereo

Opening a .ptbridge snapshot imports main and alternate audio playlists, including empty lanes. If any alternate cannot be resolved, the application asks before opening the main playlists alone. The snapshot keeps the alternates. Import.json maps each selected playlist and source event to native track indices at transfer time. Source identity, track and playlist IDs, clip and file IDs, start, offset, length, clip mute and track mute remain available for reconciliation. Supplementary metadata stays in the original snapshot.

Two channel rows on a stereo playlist require matching mono WAV sources with the same base and unique .L and .R suffixes before the extension, using case-insensitive matching. Sides follow filenames. Each receives a hard-panned track and retains the original file, trims, independent offset and identity. A single interleaved file remains one track. Mixed split and interleaved events within one playlist, incomplete pairs and ambiguous side names require a new export. Verify channel identity against reference prints.

Native version 1 tracks optionally include a take object with positive session-local group, zero-based lane and side. Main is lane zero. Side zero holds mono or interleaved audio. Sides one and two form a complete pair. Duplicate members, missing mains, incomplete pairs, auxiliaries and MIDI members fail validation. A comp needs the same layout on both lanes. Playback follows stored track mutes. Choosing a lane explicitly changes those mutes. Overlaps sum and source-anchored fades survive trims. Native take edits use half-open integer sample ranges. Comping copies clips, offsets, gain, fades and media identities into the main track, which retains its automation, fader and routing.


## Clip level, mute and source ranges

Version 1 clips accept the optional boolean muted. Omission means audible. Older transfers with baked zero gain retain silence. Clip mute, gain and fades travel together through slicing, copying and take comping. A muted clip still contributes to session length and keeps its media binding.

A text EDL can include STATE or CLIP STATE with Muted, Mute, Active, Unmuted or Play. Blank states default to active. Extended event tables can include SOURCE OFFSET or SOURCE OFFSET (SAMPLES), counted from the first frame of the matched WAV. A missing column requires a matching whole-file duration. CLIP GAIN requires a dB suffix. CLIP GAIN (DB) and CLIP GAIN DB accept signed decimal values with optional dB units. Blank gains mean unity. Supported static gain extends from −144 to +36 dB. Import rejects ambiguous fields, missing required values, non-finite values and trims beyond source bounds. Import.json records the resolved linear gain, event mute and source offset. Keep the original metadata for dynamic gain curves. These extended fields were verified on generated tab-separated exports. Actual host variants still require qualification.

## Tempo event editing

MIDI tempo changes use positive three-byte microseconds per quarter. The editor takes a tick and BPM, rounds to the nearest representable microsecond value, removes simultaneous tempo events across sequences and stores one replacement in the first MIDI track. Other events keep their relative order. An edit after the conductor end extends its end event. Removing that event preserves the extended track length. The compiler validates the updated score, including all event deltas, before publishing. The original MIDI file remains intact. A file with several tempos on one tick can be restored from undo history.


## Native MIDI sounds

An optional native MIDI patch stores wave, attack_ms, decay_ms, sustain_percent, release_ms and tuning_cents. Missing entries use the original sine, 2 ms attack, zero decay, full sustain, 8 ms release and normal tuning. Exporting MIDI writes the original performance events. The project file carries the sound settings. Tuning spans two octaves in either direction. Attack and release are capped at half the duration each and have a minimum of one sample. Decay begins at the end of attack. Release multiplies the current level and ends on the last sample. Very short events can be silent. Fundamentals at or above Nyquist are silent.

## AIFF media import

Standalone AIFF and AIFF-C migration accepts signed mono and stereo 8/16/24/32-bit integer sources, big-endian NONE and twos, little-endian sowt, and finite big-endian 32-bit FL32 or fl32. It requires a positive integer sample rate up to 1.92 MHz, one common chunk and one sound-data chunk with block size zero. The converter honors sound offsets and odd chunk padding. Declared frames must match the audio extent. Projects preserve a complete original, a bound WAV and the transfer report. Unique positive sample marker IDs and positions transfer to memory locations. Empty or invalid UTF-8 labels fall back to numeric names. Embedded playback loops, instrument definitions, ancillary metadata and timecode remain in the archived original. Compressed codecs and fractional clocks require conversion. The direct WAV picker and embedded interchange paths have separate format limits.

An optional source_media_sha256 map in the version-one companion uses original file IDs as keys and lowercase SHA-256 text as values. When supplied, every imported audio source needs a matching digest. Unknown IDs, invalid digests and unresolved selected media stop migration. The check establishes identity with the audio folder selected at capture time. Confirm that directory against the open reference session. Sessions paired to PTX continue to require the saved project hash. A standalone snapshot relies on the supplied snapshot and user-selected assets. Re-export after changes.

The library can require the reference-side identity table for a companion transfer. The application has no control for this policy. The Import.json required_original_hashes boolean records it. The presence of media hashes does not establish who authored the companion.


## Native PTX reading

**Open** reads version 10+ little-endian documents directly, in memory, against the original recordings. `inspect-ptx SESSION.ptx` prints a structural summary without media. The media folder and an `Audio Files` folder inside it are searched by file name. An exact name wins. A single variant that differs only in letter case is accepted only from a folder the user picks, and is listed. Two session recordings never share one file. The PTX is never written. A companion snapshot next to it is ignored unless opened itself.

| Information | Handling |
|---|---|
| Container | 20-byte header, page-constant byte mask derived from header byte 19, nested length-prefixed blocks. Any gap, bad count or unresolved reference stops the import |
| Audio | Each referenced WAV must match the recorded rate, channel count and frame count. No rate conversion |
| Clips | Source offset, length and placement in samples. Musical placements convert through the tempo map and round once |
| Stereo | Channel playlists become a linked, hard-balanced pair. Interleaved stereo sources must place their left channel left and right channel right on a stereo track. Other channel choices are refused. Wider tracks become centred mono tracks with a warning |
| Fades | Type, length and anchor. Crossfades extend both clips into their handles. Curves apply as linear. Raw curve codes other than 2 are reported |
| Clip mute | Inferred from 12 events in one session. Confirm against the reference application |
| MIDI | Notes, velocity, clip windows, tempo. Division reduces from 960,000 to 32,000 per quarter, at most half a native tick of rounding. Channel, controllers and instruments are not decoded |
| Markers | Number, name and position in samples or ticks. Window-layout memory locations are skipped |
| Not applied | Levels, pan, automation, clip gain, sends, buses, folders, inserts, plug-in state, alternate playlists, meter, video |

Import.json lists the plug-in identities named in the document. They are not evidence that a processor was active on a track.

Audio positions use the exact session tempo. MIDI stores whole microseconds per quarter, so the MIDI grid can sit a few samples away from audio placed musically. The largest offset in five local sessions was 8.9 samples. Overlapping notes of one key where the later note ends first use a second MIDI channel to keep their lengths. Notes shorter than 1/32000 quarter at a clip edge are omitted and counted. Shorter notes elsewhere are lengthened to one tick and counted. Audio-only sessions with a tempo map gain an empty Tempo track. Inactive fades are left out. Stereo pairs whose sides have different edit points open as unlinked tracks.
