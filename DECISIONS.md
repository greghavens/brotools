# Decisions — 2026-12-27

1. Two Rust crates separate the hardware-free engine from device and command-line code. Split further when independent lifecycle or testing needs emerge.
2. Use CPAL for initial playback and keep device types out of engine APIs. Linux uses ALSA. The local Bazzite script supplies link metadata only for the installed runtime. Replace with normal development packages in build images.
3. JSON v1 uses integer frame positions and strict field validation to prevent unnoticed losses. Unknown revisions fail. Save new paths only until backup and recovery policy is implemented.
4. Use a shared block mixer for offline and device rendering. Decode unique media before playback. This costs eight bytes per frame plus allocation overhead and limits session size. Replace with bounded prefetch before large-project qualification.
5. Hound rejected a measured 40-byte tag 3 format chunk. Retry only the observed zero-padded layout through a virtual header. Preserve source bytes. Test changed padding and null the entire reference member.
6. Prefer supported exports, aligned stems and independent audio comparisons for migration. Keep vendor automation optional. No assumption that archive ordering encodes edit order.

7. User selected MIT for original Brotools code. Distribution excludes all reference material. Preserve upstream licenses separately.
8. Use the .brotools extension for human-readable JSON sessions. Keep legacy .json open support. Use documented UTF-8 track EDLs and whole-file WAV prints for a conservative first migration route. Never guess missing offsets.
9. Use eframe with Glow for initial native windows, CPU peak summaries and GPU drawing. Session I/O and peak generation stay off the callback. Long UI stalls during large operations remain a known issue.
10. Use a preallocated rtrb queue between the CPAL input callback and recording writer. Stop on overflow and identify the partial take. Synchronized multitrack overdub remains a separate milestone.
11. Keep AAF parsing in the session-import crate. Use a staged project folder, validate the assembled session and publish the document last. Keep source media immutable. A filesystem interruption during final moves can leave an incomplete folder. Never reuse an existing destination.
12. Bound sparse playback work by skipping inactive consecutive groups while retaining original floating-point summation order. Measure worst-case dense sessions separately.

## Preserve MIDI events in musical time

Keep raw event payloads and absolute ticks in the native document. Derive notes and frame positions at compilation. This preserves unsupported messages on export and avoids cumulative rounding after tempo changes. Reject a second imported clock until explicit tempo-map merging is available. Keep audition sound independent of imported program changes and make the difference visible to users.

## Session access and monitoring

On Unix, preserve the session's permission bits during revision saves. Continue using private temporary file defaults for new standalone session, capture and export files. Project sharing needs explicit ownership, ACL and access controls before broadening those defaults. Backups remain private. No guarantee of group, ACL or extended attribute preservation.

Use exact static fader values and frame-based automation for offline audio. Smooth real-time manual trim changes over 5 ms across render blocks. Retain the outgoing stream briefly on normal pause or stop so the last sample can decay. Immediate restart or loss of a device can interrupt the transition.

## Session transfers

Use an optional Python host adapter for the independently distributed PTSL client. Keep the receiving application and importer native Rust and fully offline. Use explicit source identity for PTX companion association. Retain raw unsupported metadata alongside the native project. Hash complete WAV files, including metadata, to avoid substituting different recordings with matching names, lengths or timestamps. Prefer verified whole-asset recovery with generated local names over guessing reference paths on another OS. Full verification on the control thread adds a performance cost for large sessions.

## Test independent workflows and preserve media timing

Use generated, reproducible sessions in CI. Record licensed media checks by distinct media set and separate audio, timestamp, edit, structural, parameter and spatial evidence. Use full archive regressions only for changes that need them. Never infer session fidelity from a stereo source sum.

Hound 3.5.1 skipped unknown chunks by payload length without consuming odd padding in a generated input. Supersede decision 5 with a shared RIFF walker that checks bounds and presents the original samples behind a compact virtual header. Preserve the strict tag 3 exception. Header inspection reports per-file problems. Spot BWF keeps rejecting unusable timestamps as a batch. Frame-zero import remains explicit.

## Audio take storage

Represent take lanes as editable native tracks with optional group, lane and channel identifiers. Share recordings by media reference and copy clip edits. Migrate alternates on explicit selection to preserve the default import path for projects with unavailable takes. Use complete labelled split stereo pairs and stage both channel edits before committing. The current lane representation increases track count and retains muted lane lengths in the timeline. The playback graph still compiles on the control side.

## Native session document reading

Read PTX directly for interoperability with the user's own sessions. Field meanings come from examining session documents and testing hypotheses across them: list counts, reference bounds, BWF timestamps and tempo arithmetic. General knowledge that the format uses a page mask and tagged blocks informed the starting point. No decompiled output and no third-party parser source was consulted or copied. The mask uses no key or access control. Refuse unknown generations. Validate with a separate Python reader and generated fixtures. Keep real sessions private.

## Artwork

Icons, app icon and headers are original vector or procedural work produced for this project by GPT-6.3-Astra through a local Codex run. See assets/PROVENANCE.md. Text labels stay beside icons for accessibility.

Foreign sessions open through Open, never through a separate migration step or command. This is the user's explicit product decision.
