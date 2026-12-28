# Hardware and environment

Inspected 2026-12-27 on Bazzite 45.20261221 KDE, Linux 7.3.9 x86_64, 16 logical CPUs, 30 GiB RAM, 419 GiB available. Git, GCC, Clang, pkg-config, Python 3.14.6, 7-Zip 26.06, rustc and Cargo 1.94.0 stable present. CMake and jack_lsp absent from PATH. Rust targets installed were native Linux and Android ARM/ARM64. GPU and CUDA details supplied by user, unbenchmarked.

ALSA 1.2.16.1 runtime, no alsa.pc. PipeWire 1.6.12 exposed GA104 HDMI (LG projector default), Ryzen speakers, headset and digital microphone. Kernel PCM list showed four HDMI playback devices, ALC3254 analog duplex and alternate capture, ACP DMIC. CPAL enumerated ALSA IDs and completed a silent 48 kHz stereo f32 output stream. Capture, latency and device changes untested.

ALSA sequencer showed System, Midi Through and PipeWire clients only. Eleven hidraw endpoints included Alienware 610M, AW-ELC, DELL0A6F, Logitech receiver, keyboard and mouse, USB optical mouse and 0d62:3740. No controller identified. No reports sent.

| Platform | Audio path | MIDI and control plan |
|---|---|---|
| Linux | ALSA smoke test. Native PipeWire and JACK pending | ALSA sequencer, JACK, PipeWire, hidraw, evdev, libusb |
| macOS ARM64 and Intel | Core Audio, aggregate devices and AU hosting pending | Core MIDI, IOHIDManager and IOKit |
| Windows x64 | WASAPI pending, ASIO subject to SDK review | Windows MIDI APIs, Raw Input, HID and WinUSB |

For Focusrite, RME, Universal Audio, MOTU, PreSonus and Behringer test each model and firmware through its exposed OS endpoints first. Vendor routing, direct monitoring and DSP require separate APIs. Evaluate HDX, HD Native, HD I/O, Carbon and MTRX with authorized drivers and vendor cooperation. Do not infer DSP access from driver presence. S1, S3, S4, S6, Dock and the control app need authorized EUCON investigation. None of these products is certified here.

Start with generic MIDI learn and OSC, then verify MCU and HUI handshake, touch, faders, feedback suppression, LEDs and transport against hardware. Test disconnect, clock drift, buffer changes, multibus loopback, MIDI jitter and recovery per OS before claiming support.

## Current build update

All four target triples passed compile-time checks for the workspace. Only Linux x64 has run locally. The release desktop used Xvfb and software GL during UI automation. Native Wayland and physical GPU performance remain unmeasured. The recording adapter uses the selected mono or stereo input and the existing session rate when available. Only the queue and file path were tested with synthetic data.

On 2026-12-28 the desktop Audio I/O menu listed 30 ALSA endpoints on Linux. An explicit alsa:default output played a silent stereo 48 kHz f32 fixture. Pause, seek, resume, stop and natural completion ran without a reported error. An unavailable output ID was rejected. No physical capture was started. The selector requests 16 through 4096 frames in powers of two or the driver default. Check actual callback sizes on each platform. Test real hot-plug and disconnection during takes before certification.

Xvfb inspection with a live CPAL endpoint list confirmed that both ALSA null IDs and a 128-frame request were still selected after closing and reopening Audio I/O. No capture or buffer-size measurement is implied. The capture panel shows the initial resolved device description. Routing changes depend on driver notifications.
