---
title: Command line
---

# Command line

Everything here also works without a display.

## Commands

```sh
brotools devices
brotools inspect-wav drums.wav bass.wav
brotools import Mix.brotools drums.wav bass.wav
brotools spot-bwf Field.brotools mic1.wav mic2.wav
brotools check Mix.brotools
brotools waveform Mix.brotools Mix.svg
brotools render Mix.brotools Mix.wav
brotools play Mix.brotools
```

CLI outputs require new filenames. Play accepts an optional output device ID and the lines `pause`, `seek 48000`, `play`, `stop` and `quit`. Original Brotools code uses the [MIT License](https://github.com/greghavens/brotools/blob/main/LICENSE). Third-party code and fonts retain their [own licenses](https://github.com/greghavens/brotools/blob/main/DEPENDENCIES.md). No vendor installers, decompiled code or demo media are required or included.
