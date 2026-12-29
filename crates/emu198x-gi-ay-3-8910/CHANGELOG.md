# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.6.7](https://github.com/emu198x/gi-ay-3-8910/compare/emu198x-gi-ay-3-8910-v0.6.6...emu198x-gi-ay-3-8910-v0.6.7) - 2026-12-29

### Performance

- let the AY sound chip advance many clocks at once

## [0.6.6](https://github.com/emu198x/gi-ay-3-8910/compare/emu198x-gi-ay-3-8910-v0.6.5...emu198x-gi-ay-3-8910-v0.6.6) - 2026-12-24

### Added

- write the envelope from the data manual and move to MIT or Apache-2.0

## [0.6.5](https://github.com/emu198x/gi-ay-3-8910/compare/emu198x-gi-ay-3-8910-v0.6.4...emu198x-gi-ay-3-8910-v0.6.5) - 2026-12-24

### Fixed

- *(ay-3-8910)* use the measured volume levels

## [0.6.4](https://github.com/emu198x/gi-ay-3-8910/compare/emu198x-gi-ay-3-8910-v0.6.3...emu198x-gi-ay-3-8910-v0.6.4) - 2026-12-23

### Added

- mute a channel, and read each channel's own samples

## [0.6.3](https://github.com/emu198x/gi-ay-3-8910/compare/emu198x-gi-ay-3-8910-v0.6.2...emu198x-gi-ay-3-8910-v0.6.3) - 2026-12-04

### Fixed

- *(ay-3-8910)* support the hardware reset pin

## [0.6.2] - 2026-12-02

### Changed

- Released from its own repository, [emu198x/gi-ay-3-8910](https://github.com/emu198x/gi-ay-3-8910), with its history. No change to the code since 0.6.1.

## 0.6.1

### Added

- A YM2149 variant (`Variant`, `Ay3_8910::variant` and `set_variant`). The
  YM2149 is register-compatible but steps its envelope through 32 levels at
  twice the rate, so an envelope's period is unchanged, and its DAC has 32
  levels nominally 1.5 dB apart. The variant is configuration, not state: it
  is not serialised, so existing snapshots keep their layout and a host sets
  it again after restoring one.
- `Ay3_8910::output`, the three channels' mixed output at this instant, for
  hosts that mix the chip at their own clock instead of taking the resampled
  frame buffer, and `envelope_level`. The chip is now `Clone`.

### Fixed

- Reading port B in output mode combines the output latch with the external
  pin levels, as port A already did, so grounded controller and keyboard
  pins stay visible.

## 0.6.0

- First release under the `emu198x-gi-ay-3-8910` name.
