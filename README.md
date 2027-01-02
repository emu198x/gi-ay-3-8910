# gi-ay-3-8910

General Instrument's AY-3-8910 programmable sound generator, with its
single-port AY-3-8912 facade, as Rust crates you can use on their own.

| Crate | Registry |
|---|---|
| [`emu198x-gi-ay-3-8910`](https://github.com/emu198x/gi-ay-3-8910/tree/main/crates/emu198x-gi-ay-3-8910) | [crates.io](https://crates.io/crates/emu198x-gi-ay-3-8910) |
| [`emu198x-gi-ay-3-8912`](https://github.com/emu198x/gi-ay-3-8910/tree/main/crates/emu198x-gi-ay-3-8912) | [crates.io](https://crates.io/crates/emu198x-gi-ay-3-8912) |

Part of [Emu198x](https://emu198x.github.io/), a family of cycle-accurate
retro-computing emulators. The Spectrum 128, Amstrad CPC, MSX, Oric and other
machines use it, and so does [Play198x](https://play198x.github.io/) for `.ay`
playback.

## What it models

The AY-3-8910 is the sound chip of the ZX Spectrum 128, the Amstrad CPC, the
MSX and many arcade boards. `emu198x-gi-ay-3-8910` is the core. The
single-port `emu198x-gi-ay-3-8912` wraps it and exposes only port A.

- **Tone:** three square-wave channels.
- **Noise:** one generator, a 17-bit shift register.
- **Envelope:** one shared generator with the sixteen shapes.
- **I/O ports:** two 8-bit bidirectional ports, A (register 14) and B
  (register 15). Register 7 sets each port's direction. The host drives the
  input pins and reads the output pins. Port A can carry the pull-downs a
  motherboard ties to it, such as the Sinclair 128K's.
- **Audio:** the output is sampled at the AY clock and averaged down to the
  host's sample rate, one frame at a time.
- **Channels:** the host can mute a channel, or ask for each channel's own
  samples beside the mix.
- **Reset:** the RESET pin clears the registers and restarts the generators.
  It keeps host pin inputs, sample timing and audio already produced.
- **YM2149:** a variant of the core, selected with `set_variant`. It has a
  32-step envelope over the same period and a 32-level DAC.
- **Write watch:** an optional recorder of writes to the data port, for
  debugging music drivers.

The 8912 is the 8910 with one I/O port instead of two. Its sound core is the
same, so the 8912 crate is a thin facade over the 8910 crate. A machine that
needs port B uses the 8910 crate directly.

The chip owns no bus and makes no callbacks. The machine ticks it and reads
and drives its pins between ticks, as with every Emu198x chip.

The crates model the AY-3-8910, the AY-3-8912 and the YM2149 variant. They
make no distinction between any other part numbers or silicon revisions. I
have not checked whether any behaves differently.

## Using it

```rust
use emu198x_gi_ay_3_8910::Ay3_8910;

// AY clock (Hz), audio sample rate (Hz), samples per frame.
let mut ay = Ay3_8910::new(1_773_400, 44_100, 882);
ay.select_register(7);
ay.write_data(0b0011_1000); // tone on, noise off

// Tick once per AY clock, then collect a frame of audio.
for _ in 0..35_000 {
    ay.tick();
}
let mut samples = [0.0f32; 882];
ay.end_frame(&mut samples);
```

For the single-port part, use `emu198x_gi_ay_3_8912::Ay3_8912`. It takes the
same arguments to `new`.

The [API documentation](https://docs.rs/emu198x-gi-ay-3-8910) is on docs.rs;
the 8912 crate's is [here](https://docs.rs/emu198x-gi-ay-3-8912).

## How it is checked

Each row is a group of unit tests inside the
[8910 crate's source](https://github.com/emu198x/gi-ay-3-8910/blob/main/crates/emu198x-gi-ay-3-8910/src/lib.rs).
The test and code comments name the sources below.

| Area | Checked against |
|---|---|
| Noise rate: the shift register advances every 16 times the noise period | The General Instrument data sheet, printed p5-21 |
| Envelope rate: one step every 16 times the envelope period | The same page: a 16-step cycle at the clock divided by 256 times the period |
| A new tone, noise or envelope period counting at once, not after the old one ends | The AY-3-8910's [schematic, drawn from photographs of the die](https://github.com/lvd2/ay-3-8910_reverse_engineered) by deathsoft, with lvd's Verilog model of it (2019); for the YM2149, Nicolas Pomarède's measurements on an Atari STF (June 2017), in the notes at the top of [Hatari's `sound.c`](https://github.com/hatari/hatari/blob/main/src/sound.c) |
| The first envelope step after a write to register 13 lasting as long as the others | The same two sources |
| Envelope shapes | The data sheet's figures 1 and 2, printed p5-22 |
| Port A pull-down on the Sinclair 128K, reading `$BF` from register 14 | FUSE's `ay_registerport_read`, per a test comment |
| AY-3-8910 volume levels | Voltages [Matthew Westcott measured](https://groups.google.com/g/comp.sys.sinclair/c/-zCR2kxMryY) on a Spectrum in 2001, with Russell Marks's adjustment for its amplifier |
| YM2149 envelope steps and DAC levels | The data sheet's nominal 1.5 dB step, per a code comment |
| Tone output, register read and write, port direction and pins, reset | Expected values in the tests; they name no outside source |

The 8912 crate's tests cover its facade: register access, tone output and the
128K port A pull-down.

No test here compares the crate with a recording from a real chip. I found
none. I did simulate lvd's Verilog model beside the crate, with periods and
envelope shapes written at random, before releasing the counters above. The
tone edges matched clock for clock, leaving out writes that land on the very
clock of a compare.

## Known accuracy bugs

Every Emu198x chip shares one issue tracker, in the
[emulator's repository](https://github.com/emu198x/emu198x/issues?q=is%3Aissue%20is%3Aopen%20label%3Achip%3Agi-ay-3-8910),
where this chip's issues carry the `chip:gi-ay-3-8910` label. This list was
last checked against it on 10 December 2026.

No accuracy bugs are open against this chip.

## Uncertainties

These are places where I don't know that the crate is right.

- **The YM2149's noise counter.** When the noise period changes in mid-count,
  the chip may keep a count twice as long as the AY-3-8910's. Hatari models it
  that way; I use the AY-3-8910's circuit for both. Steady noise is the same
  either way.
- **The last microseconds before a count.** On the AY-3-8910's die, a write to
  register 13 just before a count can miss it, which makes the first envelope
  step eight clocks longer. I don't model that.
- **Volume levels on machines other than the Spectrum.** The 8910's sixteen
  levels come from one Spectrum's chip, measured by Matthew Westcott and
  adjusted by Russell Marks for the Spectrum's amplifier. Other machines
  amplify the chip differently, and other chips may vary.

## Not modelled

Nothing is recorded as deliberately left out.

## Reporting a difference from real hardware

Open an issue on
[emu198x/emu198x](https://github.com/emu198x/emu198x/issues/new/choose),
whether you use these crates on their own or inside the emulator. This
repository takes pull requests but not issues, so that every report is in
one place and nobody has to know which chip is at fault before filing.

The most useful reports name the chip and the machine it sits in, include the
program or register sequence, and say what real hardware does and how you
know: a datasheet page, a recording, or a test from a published suite.

## Contributing

See the [contributing guide](https://github.com/emu198x/.github/blob/main/CONTRIBUTING.md).
A fix should cite the hardware source it follows and come with a test that
fails without it.

## Releases and licence

Each crate is versioned on its own and bumps only when it changes; see the
changelogs for the
[8910](https://github.com/emu198x/gi-ay-3-8910/blob/main/crates/emu198x-gi-ay-3-8910/CHANGELOG.md)
and the
[8912](https://github.com/emu198x/gi-ay-3-8910/blob/main/crates/emu198x-gi-ay-3-8912/CHANGELOG.md).
Releases go through release-plz: merging its release pull request tags each
changed crate and publishes it.

Licensed under MIT or Apache-2.0, whichever you prefer. The repository's
`docs/provenance.md` says how we checked the code.
