# Working agreement

Internal records live in private/notes/, outside Git: PROGRESS.md, ROADMAP.md, ARCHITECTURE.md, COMPATIBILITY.md and FEATURE_MATRIX.md. Read them before extending the workstation. Only README.md, AGENTS.md and CLAUDE.md belong in the repository root. User documentation is the website in docs/. Update affected records and decisions with test evidence. Preserve existing work and session compatibility. Maintain independent provenance, review dependencies and keep builds usable offline after provisioning.

Keep platform adapters separate. Target Linux x86_64, Windows x86_64 and both Mac architectures. No mandatory CUDA, cloud account, proprietary licensing runtime or vendor assets. Keep audio callbacks bounded and independent of UI, locks, allocation, I/O and logging. Workspace forbids unsafe code. Document any proposed exception and isolate native interfaces.

Inspect Downloads read-only. Never execute installers automatically, circumvent protections, overwrite sessions or commit reference content. Keep local media under private/ or outside Git. Record unsupported fields and refuse lossy implicit conversion. Distinguish observations from proposals and preserve unknown plug-in state in future importers.

Run cargo fmt --check, cargo clippy --workspace --all-targets --locked -- -D warnings and cargo test --workspace --locked. See private/notes/TESTING.md for local setup and optional reference tests. Do not declare parity or hardware support without reproducible measurements.

The user requests Codex Sol (`gpt-6.2-sol`) review of the entire original Bro Tools project, including all changes. Use a structured read-only review contract with no tools or external actions. Include all original project files in the initial handoff. Follow up with every changed file and verify coverage by digest. Exclude secrets, private media, licensed reference files, generated build products and local account data. Never substitute another model or mark a failed submission reviewed. Keep the application independent of any review service.
