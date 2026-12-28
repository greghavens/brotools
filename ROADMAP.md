# Development milestones

Phase 6 native implementation and Phase 7 validation run throughout. Each increment requires review of source preservation, cross-platform tests and real-time impact.

1. **Core and migration.** Native editing, playback, BWF placement and a UTF-8 EDL subset have initial coverage. Complete framework and hardware qualification. Capture a licensed session information export, consolidated prints and reference mix. Compare named tracks, missing media, start/end frames and null residuals. Validate PTSL transfer against live exports, expand relinking across directories, compare AAF imports against actual reference exports and compare SMF fixtures against authorized exports. Gate on repeatable import with every field accounted for.
2. **Workstation core.** Expand the native editor and command history into detachable edit/mix views, tiled GPU waveforms, snapshots and recovery. Add bounded streaming, loop recording, live routing exchange, multichannel buses, delay compensation, automation writing and parameter lanes, MIDI device recording and synchronized audio capture. Gate on crash injection, punch alignment and sustained load tests.
3. **Instruments (Phase 2).** Original sampler, drums and synthesis with voice limits, expression and versioned presets. Verify deterministic MIDI playback and streaming under pressure.
4. **Effects (Phase 3).** Establish processor state, sidechain, latency, bypass and automation contracts. Test EQ, dynamics, modulation, harmonic, time, amp and restoration families with controlled signals and CPU ceilings.
5. **Advanced workflows (Phase 4).** Add offline inference, MIDI processors, spatial and ADM interchange, synchronized video and optional self-hosted collaboration. Gate branded technologies separately on authorization. Verify frame alignment and offline conflict recovery.
6. **Hardware (Phase 5).** Expand native backends and protocol adapters per HARDWARE_SUPPORT.md. Record model, OS, firmware and measured latency for each pass.
7. **Release qualification.** Validate host isolation and missing-state recovery for CLAP, VST3, LV2 and AU. Run platform soak tests, accessibility checks and signed offline installation trials. Publish performance, compatibility and license reports.

## Risk register

| Risk | Response and exit test |
|---|---|
| Migration loses edits or metadata | Keep originals, diff manifests and surface all unsupported fields |
| Decoder accepts malformed input or exhausts memory | Bound sizes, fuzz parsers, isolate decoders and test corrupted fixtures |
| Callback deadline misses at high density | Index active clips, cap graph admission, measure p99.99 and worst block against deadline |
| Disk starvation or interrupted save | Prefetch, gap reporting, journal replay and power-loss testing |
| Backend drift or plug-in stall | Timestamp calibration, worker deadlines, crash containment and hotplug stress |
| Platform or vendor lock-in | Offline builds, native CI, portable formats and separate SDK review |
