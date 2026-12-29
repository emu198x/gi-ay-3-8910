# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.1.6](https://github.com/emu198x/gi-ay-3-8910/compare/emu198x-gi-ay-3-8912-v0.1.5...emu198x-gi-ay-3-8912-v0.1.6) - 2026-12-29

### Performance

- let the AY sound chip advance many clocks at once

## [0.1.5](https://github.com/emu198x/gi-ay-3-8910/compare/emu198x-gi-ay-3-8912-v0.1.4...emu198x-gi-ay-3-8912-v0.1.5) - 2026-12-24

### Added

- write the envelope from the data manual and move to MIT or Apache-2.0

## [0.1.4](https://github.com/emu198x/gi-ay-3-8910/compare/emu198x-gi-ay-3-8912-v0.1.3...emu198x-gi-ay-3-8912-v0.1.4) - 2026-12-24

### Fixed

- *(ay-3-8910)* use the measured volume levels

## [0.1.3](https://github.com/emu198x/gi-ay-3-8910/compare/emu198x-gi-ay-3-8912-v0.1.2...emu198x-gi-ay-3-8912-v0.1.3) - 2026-12-23

### Added

- mute a channel, and read each channel's own samples

## [0.1.2] - 2026-12-04

### Changed

- Use `emu198x-gi-ay-3-8910` 0.6.3, which adds support for the PSG reset pin.

## [0.1.1] - 2026-12-02

### Changed

- Released from its own repository, [emu198x/gi-ay-3-8910](https://github.com/emu198x/gi-ay-3-8910), with its history. No change to the code since 0.1.0.

## 0.1.0

### Added

- First release under the `emu198x-gi-ay-3-8912` name. Until now the crate was
  `gi-ay-3-8912`, versioned with the Emu198x suite and unpublished; the entries below are from that name.

## [0.2.0](https://github.com/emu198x/emu198x/releases/tag/gi-ay-3-8912-v0.2.0) - 2026-06-04

### Other

- *(release)* independent per-machine versioning, baseline 0.2.0
- Open Emu198x for public release
- Tree housekeeping: project relocation paths + Cargo.lock
- AY R14 / R15: model the Sinclair 128K port-A pull (0xBF)
- Expose AY-3-8912 register file as runtime queries
- Apply mechanical Rust formatting cleanup
- commit mechanical cleanup across diagnostics
- Run rustfmt across the workspace
- Add ZX Spectrum 128K + Sinclair 7K010E ULA + AY-3-8912
