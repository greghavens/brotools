# Dependency record

Cargo.lock pins registry sources and checksums. Review updates with cargo tree and cargo metadata per target. Versions below are from this build.

| Direct crate | License from manifest | Reason |
|---|---|---|
| cfb 0.17.0 | MIT | Portable compound file reader, no installed AAF SDK |
| percent-encoding 2.3.2 | MIT or Apache-2.0 | UTF-8 WAV locator basenames |
| cpal 0.18.2 | Apache-2.0 | Device enumeration, typed streams. Optional ASIO, JACK and PipeWire features off |
| hound 3.5.1 | Apache-2.0 | Small PCM/float WAV reader and writer. Older parser, limited format tolerance, retain regression tests |
| serde 1.0.230, serde_json 1.0.157 | MIT or Apache-2.0 | Strict typed metadata with explicit version |
| tempfile 3.27.0 | MIT or Apache-2.0 | Same-directory staged writes and private test directories |

Linux metadata includes MIT, Apache, Unicode, ISC, Zlib, CC0 and font-specific obligations among other license expressions. Include applicable license texts and notices before distribution. CPAL uses alsa and alsa-sys with pre-generated bindings and dynamically linked system libasound. Review platform libraries, target-specific transitive dependencies, packaged notices and runtime redistribution separately before release. Original Brotools code is MIT licensed. No project unsafe Rust.

The artwork in assets/ is original and adds no crate. PNG decoding reuses the image support already in eframe.

Research tooling uses installed Python standard library including SQLite and external 7-Zip. CI uses GitHub-hosted runners. None bundled with the workstation. No SDK or commercial plug-in adopted.

## Desktop and capture additions

| Dependency | Manifest license | Selection |
|---|---|---|
| eframe/egui 0.33.3 | MIT or Apache-2.0 | Native GPU window with Glow, X11 and Wayland. Review future wgpu migration and accessibility |
| rfd 0.15.4 | MIT | Native file dialogs and desktop portal |
| rtrb 0.4.1 | MIT or Apache-2.0 | SPSC queue between capture and writer |
| NumPy 2.5.1 | BSD-3-Clause, 0BSD, MIT, Zlib and CC0-1.0 per installed metadata | Independent validation in CI and optional private checks. No application runtime dependency. Review bundled library notices before any redistribution |

The epaint default fonts package declares OFL-1.1 and Ubuntu-font-1.0 alongside code licenses. Include font notices and review all target-specific and transitive obligations before distributing binaries. The MIT license applies to original code only.

The MIDI reader, writer, clock and oscillator are original Rust. Serde's rc feature serializes shared event arrays as plain arrays. Mido 1.3.3 (MIT) and its packaging dependency are optional test tools outside the application. No external sound bank required.

RustCrypto sha2 0.11.3 (MIT or Apache-2.0, default features disabled) supplies whole-file SHA-256 for asset identity. Reviewed its registry manifest and locked dependency set before adoption. The optional external capture environment uses py-ptsl 602.0.1 (BSD-3-Clause), grpcio 1.76.0, protobuf 7.37.1 and typing-extensions 4.16.0. The isolated test installation uses only the required runtime wheels. No reference SDK binary, Python interpreter or RPC dependency is linked into the application. Verify vendor access and third-party distribution obligations before shipping any host tools.

same-file 1.0.6 and its dependency winapi-util 0.1.11 (both MIT or Unlicense) are compiled for Windows only. They compare volume and file index so hard links to one recording are recognized. The standard library offers this on Unix only. Their unsafe calls stay inside those crates. Read the Windows source before adoption.
