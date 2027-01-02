//! General Instrument AY-3-8910 Programmable Sound Generator.
//!
//! Source references:
//! - General Instrument, *AY-3-8910/8912 Programmable Sound Generator* data
//!   manual. Page numbers in the comments are its own.
//!
//! 3 square-wave tone channels, 1 noise generator, an envelope generator,
//! and **two** 8-bit bidirectional I/O ports (A = register 14, B =
//! register 15). The single-port AY-3-8912 (no port B) is a thin facade
//! over this core; see the `emu198x-gi-ay-3-8912` crate.
//!
//! The I/O ports carry no sound; machines use them for keyboard scanning,
//! joysticks, printers, and bank/LED control. Port direction is set by
//! mixer register 7 (bit 6 = port A, bit 7 = port B: 1 = output). The
//! host feeds input-pin state via [`Ay3_8910::set_port_a_input_mask`] /
//! [`Ay3_8910::set_port_b_input`] and reads the chip's output drive via
//! [`Ay3_8910::port_a_output`] / [`Ay3_8910::port_b_output`].
//!
//! On the Spectrum 128K (which uses the 8912, port A only):
//! - AY clock = CPU clock / 2 = 1.7734 MHz
//! - Register select: OUT to port $FFFD
//! - Data write: OUT to port $BFFD
//! - Data read: IN from port $FFFD

pub mod watch;
pub use watch::{AyWriteRecord, AyWriteWatch, DEFAULT_AY_WATCH_CAP};

/// Which member of the family the chip is.
///
/// The Yamaha YM2149 is register-compatible with the AY-3-8910 but has a
/// finer envelope: 32 steps of half the duration instead of 16, so an
/// envelope's period is unchanged. Its DAC has 32 levels, nominally 1.5 dB
/// apart; a fixed volume `v` (1-15) plays at level `2v + 1`. The Atari ST
/// and the MSX turboR use it.
///
/// The variant is configuration, not state: it is not serialised, so a host
/// re-applies it with [`Ay3_8910::set_variant`] after restoring a snapshot.
/// That keeps the serialised layout of every AY-3-8910 host unchanged.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Variant {
    #[default]
    Ay3_8910,
    Ym2149,
}

/// The YM2149's 32-level DAC: level `n` is 1.5 dB × (31 − n) below full
/// scale, the data sheet's nominal step, and level 0 is silence.
static YM_VOLUME: [f32; 32] = {
    let mut table = [0.0f32; 32];
    // 10^(-1.5/20): the ratio between adjacent levels.
    let step = 0.841_395_1f32;
    let mut level = 31;
    let mut value = 1.0f32;
    while level > 0 {
        table[level] = value;
        value *= step;
        level -= 1;
    }
    table
};

/// The AY-3-8910's sixteen volume levels, 0 (silent) to 15 (full).
///
/// Matthew Westcott measured the AY in a ZX Spectrum in December 2001, and
/// Russell Marks adjusted the readings for the Spectrum's own amplification.
/// Both gave the numbers away for any use, in the comp.sys.sinclair thread
/// "AY output measurements":
/// <https://groups.google.com/g/comp.sys.sinclair/c/-zCR2kxMryY>
///
/// `volume_levels_follow_the_measured_voltages` works them out again from
/// the voltages.
static VOLUME: [f32; 16] = [
    0.0000, 0.0137, 0.0205, 0.0291, 0.0423, 0.0618, 0.0847, 0.1369, 0.1691, 0.2647, 0.3527, 0.4499,
    0.5704, 0.6873, 0.8482, 1.0000,
];

/// What an envelope does once a ramp has reached its last level.
#[derive(Clone, Copy)]
enum AfterRamp {
    /// Stay at this level until the shape register is written again.
    HoldAt(u8),
    /// Run the same ramp again: a sawtooth.
    Repeat,
    /// Run the ramp the other way: a triangle.
    Reverse,
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct Ay3_8910 {
    /// The 16 registers (directly readable/writable).
    regs: [u8; 16],
    /// Currently selected register (0-15).
    selected: u8,

    // Tone generators (3 channels)
    /// How many internal clocks each counter needs to reach its period, less
    /// one. The chip counts up, so writing a period changes this by as much;
    /// see [`Ay3_8910::write_data`]. Read it as signed: below zero, the count
    /// has passed a period that was just shortened.
    tone_counter: [u16; 3],
    tone_output: [bool; 3],

    // Noise generator
    /// As `tone_counter`.
    noise_counter: u16,
    noise_output: bool,
    /// 17-bit LFSR, taps at bits 0 and 3.
    noise_lfsr: u32,
    /// `/2` prescale: the LFSR advances only every *other* noise-counter expiry,
    /// giving `f_noise = f_clock/(16·NP)` (see [`Ay3_8910::tick`]).
    noise_prescale: bool,

    // Envelope generator
    /// As `tone_counter`.
    env_counter: u32,
    /// Current ramp direction: `true` = rising (attack), `false` = falling
    /// (decay). Seeded from R13 bit 2 on write and flipped on each wrap for the
    /// alternating (triangle) shapes.
    env_att: bool,
    env_holding: bool,
    /// Current envelope output level (0-15).
    env_level: u8,
    /// `/2` prescale: the envelope steps only every *other* env-counter expiry
    /// (see [`Ay3_8910::tick`]).
    env_prescale: bool,

    /// Internal clock prescaler (0-7). The AY divides its input clock
    /// by 8 before driving tone, noise, and envelope counters.
    prescaler: u8,

    // Audio output accumulation (Bresenham-style integer timing)
    /// Accumulated output level for the current audio sample.
    sample_accum: f32,
    /// Number of AY ticks accumulated in the current sample.
    sample_ticks: u32,
    /// Bresenham error accumulator for sample timing.
    sample_error: u32,
    /// AY clock rate (for Bresenham division).
    ay_clock_hz: u32,
    /// Audio sample rate (for Bresenham division).
    sample_rate: u32,
    /// Output sample buffer for the current frame.
    samples: Vec<f32>,
    /// Number of samples written this frame.
    samples_written: usize,

    /// Host-side wiring of AY I/O port A (register 14). The chip's
    /// physical pins read whatever the host motherboard ties them to
    /// when in input mode; in output mode the chip drives the pins,
    /// but pulls / open-drain tie-downs on the board AND with the
    /// driven value. On the Sinclair 128K family this mask is `0xBF`
    /// (bit 6 = serial CTS, always low). On a chip with no external
    /// wiring the mask is `0xFF` and `read_data` returns the stored
    /// register value unmodified — the default.
    #[serde(default = "default_port_a_input_mask")]
    port_a_input_mask: u8,

    /// Host-side state of I/O port B (register 15) input pins. When port
    /// B is in input mode the chip reads these pins, not the stored
    /// register; the host drives them (e.g. the Tatung Einstein hangs its
    /// keyboard column lines off port B). Defaults to `0xFF` (no wiring).
    #[serde(default = "default_port_b_input")]
    port_b_input: u8,

    /// AY-3-8910 or YM2149; see [`Variant`].
    #[serde(skip)]
    variant: Variant,

    /// Host-side channel controls. Configuration like `variant`, so not
    /// serialised.
    #[serde(skip)]
    channels: Channels,
}

/// Which channels the host leaves out of the mix, and what each has played.
#[derive(Clone, Default)]
struct Channels {
    muted: [bool; 3],
    /// Set by [`Ay3_8910::record_channels`]; the buffers are empty otherwise.
    recorded: bool,
    accum: [f32; 3],
    samples: [Vec<f32>; 3],
}

impl Channels {
    /// Finish an output sample that averages `ticks` AY ticks.
    fn emit(&mut self, index: usize, ticks: u32) {
        if self.recorded {
            for (samples, accum) in self.samples.iter_mut().zip(&mut self.accum) {
                samples[index] = std::mem::take(accum) / ticks as f32;
            }
        }
    }
}

fn default_port_a_input_mask() -> u8 {
    0xFF
}

fn default_port_b_input() -> u8 {
    0xFF
}

impl Ay3_8910 {
    /// Create a new AY chip.
    ///
    /// - `ay_clock_hz`: AY clock frequency (e.g., 1_773_400 for 128K Spectrum)
    /// - `sample_rate`: audio output sample rate (e.g., 44100)
    /// - `samples_per_frame`: pre-allocated buffer size
    pub fn new(ay_clock_hz: u32, sample_rate: u32, samples_per_frame: usize) -> Self {
        Self {
            regs: [0; 16],
            selected: 0,
            tone_counter: [0; 3],
            tone_output: [false; 3],
            noise_counter: 0,
            noise_output: false,
            noise_lfsr: 1, // Must be non-zero
            noise_prescale: false,
            env_counter: 0,
            env_att: false,
            env_holding: false,
            env_level: 0,
            env_prescale: false,
            prescaler: 0,
            sample_accum: 0.0,
            sample_ticks: 0,
            sample_error: 0,
            ay_clock_hz,
            sample_rate,
            samples: vec![0.0; samples_per_frame],
            samples_written: 0,
            port_a_input_mask: default_port_a_input_mask(),
            port_b_input: default_port_b_input(),
            variant: Variant::Ay3_8910,
            channels: Channels::default(),
        }
    }

    /// Pulse the active-low RESET pin.
    ///
    /// Clear the registers and restart the internal generators. Host pin
    /// inputs, resampling phase and audio already produced are retained.
    pub fn reset(&mut self) {
        self.regs = [0; 16];
        self.selected = 0;
        self.tone_counter = [0; 3];
        self.tone_output = [false; 3];
        self.noise_counter = 0;
        self.noise_output = false;
        self.noise_lfsr = 1;
        self.noise_prescale = false;
        self.env_counter = 0;
        self.env_att = false;
        self.env_holding = false;
        self.env_level = 0;
        self.env_prescale = false;
        self.prescaler = 0;
    }

    /// Configure the host-side wiring of AY I/O port A (register 14).
    /// Bits that are pulled low on the motherboard read back as 0 even
    /// when the chip drives them high. On the Sinclair 128K family
    /// this mask is `0xBF` (bit 6 = serial CTS, tied low). Defaults to
    /// `0xFF` (no external wiring); set it once at machine
    /// construction time.
    pub fn set_port_a_input_mask(&mut self, mask: u8) {
        self.port_a_input_mask = mask;
    }

    /// Drive the input-pin state of I/O port B (register 15). Used by the
    /// host when port B is wired to an external input — e.g. the Einstein
    /// keyboard columns. Input-mode reads return this state; output-mode
    /// reads combine it with the output latch, as on port A.
    pub fn set_port_b_input(&mut self, value: u8) {
        self.port_b_input = value;
    }

    /// The value the chip drives on I/O port A (register 14) — the stored
    /// register contents. Meaningful when port A is in output mode (mixer
    /// register 7 bit 6 = 1); machines that use port A as an output (the
    /// Einstein drives the keyboard row select here) read it through this.
    #[must_use]
    pub fn port_a_output(&self) -> u8 {
        self.regs[14]
    }

    /// The value the chip drives on I/O port B (register 15) — the stored
    /// register contents. Meaningful when port B is in output mode (mixer
    /// register 7 bit 7 = 1).
    #[must_use]
    pub fn port_b_output(&self) -> u8 {
        self.regs[15]
    }

    /// Select which register (0-15) subsequent reads/writes address.
    /// On the Spectrum: OUT to port $FFFD.
    pub fn select_register(&mut self, reg: u8) {
        self.selected = reg & 0x0F;
    }

    /// Write a value to the currently selected register.
    /// On the Spectrum: OUT to port $BFFD.
    ///
    /// A new tone, noise or envelope period counts at once. General
    /// Instrument's data manual (p5-20 and p5-21) speaks of counting down, but
    /// the chips count up, and start again on reaching the period or finding
    /// themselves past it. A longer period stretches the count in progress.
    /// One no longer than the count so far ends it at the next internal clock.
    ///
    /// The AY-3-8910's die has comparators that do this (schematic by
    /// deathsoft and Verilog model by lvd, *ay-3-8910_reverse_engineered*,
    /// 2019). Nicolas Pomarède measured the same on an Atari STF's YM2149
    /// (notes of June 2017 in Hatari's `sound.c`).
    pub fn write_data(&mut self, val: u8) {
        let reg = self.selected as usize;
        // Mask register values to their valid bit widths
        let masked = match reg {
            1 | 3 | 5 => val & 0x0F, // Coarse tone: 4 bits
            6 => val & 0x1F,         // Noise period: 5 bits
            7 => val,                // Mixer: all 8 bits
            8..=10 => val & 0x1F,    // Volume + envelope mode: 5 bits
            13 => {
                // Writing to envelope shape (re)starts the envelope at the start
                // of its first ramp: direction from the Attack bit, level at that
                // ramp's beginning (0 if rising, 15 if falling).
                self.env_att = val & 0x04 != 0;
                self.env_level = if self.env_att { 0 } else { self.env_max() };
                // The period counter starts again too, so the first level
                // lasts a whole step: two counts on the AY-3-8910 (the die's
                // divide-by-two is reset with the counter), one on the YM2149.
                self.env_counter = self.envelope_period() - 1;
                self.env_holding = false;
                self.env_prescale = true;
                val & 0x0F
            }
            _ => val,
        };

        match reg {
            0..=5 => {
                let ch = reg / 2;
                let old = self.tone_period(ch);
                self.regs[reg] = masked;
                let change = self.tone_period(ch).wrapping_sub(old);
                self.tone_counter[ch] = self.tone_counter[ch].wrapping_add(change);
            }
            6 => {
                let old = self.noise_period();
                self.regs[reg] = masked;
                let change = self.noise_period().wrapping_sub(old);
                self.noise_counter = self.noise_counter.wrapping_add(change);
            }
            11 | 12 => {
                let old = self.envelope_period();
                self.regs[reg] = masked;
                let change = self.envelope_period().wrapping_sub(old);
                self.env_counter = self.env_counter.wrapping_add(change);
            }
            _ => self.regs[reg] = masked,
        }
    }

    /// Read the currently selected register's value.
    /// On the Spectrum: IN from port $FFFD.
    ///
    /// Registers 14 and 15 are I/O ports on the AY-3-8910 (R15 absent
    /// on the -8912). The chip reads the pin state, not the stored
    /// register. In input mode the pin is whatever the host wires
    /// drive to it (`port_a_input_mask` carries that). In output mode
    /// the chip drives the pin but board-side pull-downs AND with the
    /// driven value — same mask applies. This matches what FUSE does
    /// at `peripherals/sound/ay.c:ay_registerport_read`, and is the
    /// difference that lets late-Ocean 128K loaders (Rainbow Islands,
    /// Bubble Bobble, Out Run) detect the Sinclair 128K via reading
    /// back `0xBF` after writing `0xFF` to R14. R15 (port B) reads the
    /// host-driven [`Self::set_port_b_input`] state, combined with its output
    /// latch when in output mode.
    pub fn read_data(&self) -> u8 {
        let reg = self.selected as usize;
        match reg {
            14 => {
                if self.regs[7] & 0x40 != 0 {
                    self.regs[14] & self.port_a_input_mask
                } else {
                    self.port_a_input_mask
                }
            }
            15 => {
                if self.regs[7] & 0x80 != 0 {
                    self.regs[15] & self.port_b_input
                } else {
                    self.port_b_input
                }
            }
            _ => self.regs[reg],
        }
    }

    /// The currently selected register index (0-15).
    ///
    /// Used by the runtime query layer (`spectrum.ay.selected_register`)
    /// and by snapshot serialisers that need to capture the chip's
    /// register-pointer state alongside the file. Distinct from
    /// `read_data`, which returns the *value* of that register.
    #[must_use]
    pub fn selected_register(&self) -> u8 {
        self.selected
    }

    /// Borrow the full 16-register file in index order.
    ///
    /// Each entry is the post-mask value (e.g. coarse-tone registers
    /// have already been clipped to 4 bits). Used by the runtime
    /// query layer (`spectrum.ay.registers`) so debuggers and tools
    /// can inspect the chip without driving 16 separate
    /// `select` + `read_data` round-trips.
    #[must_use]
    pub fn registers(&self) -> &[u8; 16] {
        &self.regs
    }

    /// Advance one AY clock cycle. Call at ay_clock_hz rate.
    ///
    /// The AY divides its input clock by 8 internally. Tone, noise,
    /// and envelope counters only advance every 8th input clock.
    /// Audio output is sampled every tick for accurate downsampling.
    pub fn tick(&mut self) {
        // Prescaler: divide input clock by 8
        self.prescaler += 1;
        if self.prescaler >= 8 {
            self.prescaler = 0;

            // -- Tone generators --
            for ch in 0..3 {
                if self.tone_counter[ch].cast_signed() <= 0 {
                    self.tone_counter[ch] = self.tone_period(ch);
                    self.tone_output[ch] = !self.tone_output[ch];
                }
                self.tone_counter[ch] -= 1;
            }

            // -- Noise generator --
            if self.noise_counter.cast_signed() <= 0 {
                self.noise_counter = self.noise_period();
                // The LFSR advances only every *other* counter expiry — a /2
                // prescale giving f_noise = f_clock/(16·NP), per the GI data sheet
                // (p5-21, Noise Generator Control). Clocking on every
                // expiry (f_clock/(8·NP)) makes noise an octave too bright. (#153)
                self.noise_prescale = !self.noise_prescale;
                if self.noise_prescale {
                    // 17-bit LFSR: new bit = bit 0 XOR bit 3
                    let bit = (self.noise_lfsr ^ (self.noise_lfsr >> 3)) & 1;
                    self.noise_lfsr = (self.noise_lfsr >> 1) | (bit << 16);
                    self.noise_output = self.noise_lfsr & 1 != 0;
                }
            }
            self.noise_counter -= 1;

            // -- Envelope generator --
            if !self.env_holding {
                if self.env_counter.cast_signed() <= 0 {
                    self.env_counter = self.envelope_period();
                    // The envelope steps only every *other* counter expiry — the
                    // GI data sheet's f_clock/(256·EP) for a 16-step cycle (p5-21),
                    // which is /16 per step. Stepping on every expiry plays
                    // every volume envelope an octave too fast. (#152)
                    // The YM2149's 32-step envelope steps on every expiry.
                    self.env_prescale = !self.env_prescale;
                    if self.env_prescale || self.variant == Variant::Ym2149 {
                        self.advance_envelope();
                    }
                }
                self.env_counter -= 1;
            }
        }

        // -- Compute output (sampled at full AY clock rate for accurate downsampling) --
        let levels = self.channel_levels();
        self.resample(levels, self.mix(levels));
    }

    /// Advance `clocks` clock cycles: the same as that many [`Self::tick`]s.
    ///
    /// The output only changes when the divide-by-8 prescaler wraps, so it is
    /// worked out once for the clocks in between.
    pub fn run(&mut self, mut clocks: u32) {
        while clocks > 0 {
            let steady = clocks.min(u32::from(7_u8.saturating_sub(self.prescaler)));
            if steady == 0 {
                self.tick();
                clocks -= 1;
                continue;
            }
            self.prescaler += steady as u8;
            let levels = self.channel_levels();
            let output = self.mix(levels);
            for _ in 0..steady {
                self.resample(levels, output);
            }
            clocks -= steady;
        }
    }

    /// Average one clock's output into the current sample.
    #[inline]
    fn resample(&mut self, levels: [f32; 3], output: f32) {
        if self.channels.recorded {
            for (accum, level) in self.channels.accum.iter_mut().zip(levels) {
                *accum += level;
            }
        }

        // -- Bresenham-style audio downsampling --
        // Accumulate output for averaging over each audio sample period.
        self.sample_accum += output;
        self.sample_ticks += 1;

        // Emit a sample when the Bresenham accumulator overflows.
        // This evenly distributes sample_rate samples across ay_clock_hz ticks
        // with zero floating-point drift.
        self.sample_error += self.sample_rate;
        if self.sample_error >= self.ay_clock_hz {
            self.sample_error -= self.ay_clock_hz;
            if self.samples_written < self.samples.len() {
                self.samples[self.samples_written] = self.sample_accum / self.sample_ticks as f32;
                self.channels.emit(self.samples_written, self.sample_ticks);
                self.samples_written += 1;
            }
            self.sample_accum = 0.0;
            self.sample_ticks = 0;
        }
    }

    /// Finish the frame and write audio samples to the output buffer.
    /// Samples are in the range 0.0 to 1.0.
    pub fn end_frame(&mut self, out: &mut [f32]) {
        // Flush any remaining partial sample (carries the accumulator
        // state across frames — no discontinuity at boundaries).
        if self.sample_ticks > 0 {
            if self.samples_written < self.samples.len() {
                self.samples[self.samples_written] = self.sample_accum / self.sample_ticks as f32;
                self.channels.emit(self.samples_written, self.sample_ticks);
                self.samples_written += 1;
            }
            // Don't reset sample_accum/sample_ticks — the partial sample
            // continues into the next frame for seamless audio.
            self.sample_accum = 0.0;
            self.sample_ticks = 0;
        }

        let n = out.len().min(self.samples_written);
        out[..n].copy_from_slice(&self.samples[..n]);
        // Zero any remaining output slots
        for s in &mut out[n..] {
            *s = 0.0;
        }
        self.samples_written = 0;
    }

    /// The mixed output of the three channels right now, 0.0 to 1.0.
    ///
    /// For hosts that mix the chip at their own clock rather than taking
    /// the resampled buffer from [`Ay3_8910::end_frame`], such as an NES
    /// cartridge feeding its audio pin every CPU cycle.
    #[must_use]
    pub fn output(&self) -> f32 {
        self.mix(self.channel_levels())
    }

    /// Leave a channel (0-2 for A-C) out of the mixed output, or put it back.
    ///
    /// This is the host's own mixer, not the chip's: no register changes and
    /// the generators keep running. A snapshot does not hold it. Channels
    /// past 2 are ignored.
    pub fn set_channel_muted(&mut self, channel: usize, muted: bool) {
        if let Some(slot) = self.channels.muted.get_mut(channel) {
            *slot = muted;
        }
    }

    /// Keep each channel's own samples for [`Self::channel_samples`], or stop.
    ///
    /// Off to begin with, because most hosts only want the mix. Turning it on
    /// allocates once; ticking never does. Call it again after restoring a
    /// snapshot.
    pub fn record_channels(&mut self, recorded: bool) {
        let len = if recorded { self.samples.len() } else { 0 };
        self.channels.recorded = recorded;
        self.channels.accum = [0.0; 3];
        self.channels.samples = std::array::from_fn(|_| vec![0.0; len]);
    }

    /// One channel's samples, 0.0 to 1.0, whether or not it is muted.
    ///
    /// They line up with those [`Self::end_frame`] writes. Read them after it
    /// and before the next [`Self::tick`], as far as the frame's length.
    /// Empty for a channel past 2, or if [`Self::record_channels`] is off.
    #[must_use]
    pub fn channel_samples(&self, channel: usize) -> &[f32] {
        self.channels
            .samples
            .get(channel)
            .map_or(&[], Vec::as_slice)
    }

    /// Number of samples generated this frame so far.
    pub fn samples_per_frame(&self) -> usize {
        self.samples.len()
    }

    // -- Internal helpers --

    // A period of 0 is the same as 1 in all three: the counter has always
    // counted once by the time it is compared.

    fn tone_period(&self, ch: usize) -> u16 {
        let fine = self.regs[ch * 2] as u16;
        let coarse = (self.regs[ch * 2 + 1] & 0x0F) as u16;
        ((coarse << 8) | fine).max(1)
    }

    fn noise_period(&self) -> u16 {
        u16::from(self.regs[6] & 0x1F).max(1)
    }

    fn envelope_period(&self) -> u32 {
        let fine = self.regs[11] as u32;
        let coarse = self.regs[12] as u32;
        ((coarse << 8) | fine).max(1)
    }

    /// Move the envelope on by one step: along the current ramp, or from the
    /// ramp's last level to whatever the shape does next.
    ///
    /// The generator is a 4-bit counter that counts up or down (GI data sheet,
    /// p5-21, Envelope Shape/Cycle Control). A ramp visits every level once,
    /// so it fills one envelope period (p5-22, Fig. 2).
    fn advance_envelope(&mut self) {
        let max = self.env_max();
        let at_last_level = if self.env_att {
            self.env_level >= max
        } else {
            self.env_level == 0
        };

        if !at_last_level {
            if self.env_att {
                self.env_level += 1;
            } else {
                self.env_level -= 1;
            }
            return;
        }

        match self.after_ramp() {
            AfterRamp::HoldAt(level) => {
                self.env_level = level;
                self.env_holding = true;
            }
            // Jump back to the level this ramp started from.
            AfterRamp::Repeat => self.env_level = if self.env_att { 0 } else { max },
            // The next ramp starts from the level this one ended on, so that
            // level lasts two steps: the "0 0" at the foot of Fig. 2.
            AfterRamp::Reverse => self.env_att = !self.env_att,
        }
    }

    /// What the selected shape draws after a ramp, read from the GI data
    /// sheet's Fig. 1 (p5-22). The data sheet numbers registers in octal, so
    /// its R15 is `regs[13]`; the bits are Continue, Attack, Alternate, Hold.
    fn after_ramp(&self) -> AfterRamp {
        match self.regs[13] & 0x0F {
            0b1000 | 0b1100 => AfterRamp::Repeat,
            0b1010 | 0b1110 => AfterRamp::Reverse,
            0b1011 | 0b1101 => AfterRamp::HoldAt(self.env_max()),
            // 1001, 1111, and every shape with Continue clear.
            _ => AfterRamp::HoldAt(0),
        }
    }

    /// The envelope's top level: 15, or 31 on the YM2149.
    fn env_max(&self) -> u8 {
        match self.variant {
            Variant::Ay3_8910 => 15,
            Variant::Ym2149 => 31,
        }
    }

    /// Make the chip an AY-3-8910 or a YM2149. Call it after construction
    /// and again after restoring a snapshot; see [`Variant`].
    pub fn set_variant(&mut self, variant: Variant) {
        self.variant = variant;
        let max = self.env_max();
        self.env_level = self.env_level.min(max);
    }

    /// Which member of the family the chip is.
    #[must_use]
    pub fn variant(&self) -> Variant {
        self.variant
    }

    /// The current envelope level: 0-15, or 0-31 on the YM2149.
    #[must_use]
    pub fn envelope_level(&self) -> u8 {
        self.env_level
    }

    /// Each channel's level right now, 0.0 to 1.0.
    fn channel_levels(&self) -> [f32; 3] {
        let mixer = self.regs[7];

        std::array::from_fn(|ch| {
            let tone_enable = mixer & (1 << ch) == 0; // Active low
            let noise_enable = mixer & (8 << ch) == 0; // Active low

            let tone_out = !tone_enable || self.tone_output[ch];
            let noise_out = !noise_enable || self.noise_output;
            let channel_on = tone_out && noise_out;

            let vol_reg = self.regs[8 + ch];
            let level = if vol_reg & 0x10 != 0 {
                // Envelope mode
                self.env_level
            } else {
                vol_reg & 0x0F
            };

            if !channel_on {
                0.0
            } else if self.variant == Variant::Ym2149 {
                let level = if vol_reg & 0x10 != 0 {
                    level
                } else if level == 0 {
                    0
                } else {
                    level * 2 + 1
                };
                YM_VOLUME[usize::from(level)]
            } else {
                VOLUME[level as usize]
            }
        })
    }

    /// The channels the host has not muted, summed.
    fn mix(&self, levels: [f32; 3]) -> f32 {
        let mut total = 0.0f32;
        for (level, muted) in levels.into_iter().zip(self.channels.muted) {
            if !muted {
                total += level;
            }
        }
        // Normalize: max is 3.0 (3 channels at full volume)
        total / 3.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `run` must be indistinguishable from the same number of `tick`s, for
    /// random registers, lengths and both chips.
    #[test]
    fn a_run_matches_single_ticks() {
        let mut state = 0x5EED_8910_u64;
        let mut rng = move |n: u64| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 20) % n
        };
        for variant in [Variant::Ay3_8910, Variant::Ym2149] {
            let mut run = Ay3_8910::new(1_789_773, 48_000, 960);
            run.set_variant(variant);
            run.record_channels(true);
            let mut ticked = run.clone();
            let (mut out, mut expected) = ([0.0; 960], [0.0; 960]);
            let mut heard = 0;
            for turn in 0..20_000 {
                let clocks = [rng(4), rng(20), rng(300)][rng(3) as usize] as u32;
                if rng(3) == 0 {
                    let (reg, value) = (rng(14) as u8, rng(256) as u8);
                    for ay in [&mut run, &mut ticked] {
                        ay.select_register(reg);
                        ay.write_data(value);
                    }
                }
                run.run(clocks);
                (0..clocks).for_each(|_| ticked.tick());
                assert_eq!(
                    serde_json::to_string(&run).expect("saves"),
                    serde_json::to_string(&ticked).expect("saves"),
                    "turn {turn}"
                );
                if rng(200) == 0 {
                    run.end_frame(&mut out);
                    ticked.end_frame(&mut expected);
                    assert_eq!(out, expected, "turn {turn}");
                    heard += out.iter().filter(|&&sample| sample > 0.0).count();
                    for channel in 0..3 {
                        assert_eq!(
                            run.channel_samples(channel),
                            ticked.channel_samples(channel)
                        );
                    }
                }
            }
            assert!(heard > 10_000, "too quiet a test: {heard} samples");
        }
    }

    /// The table is Westcott's voltages, scaled to run from 0 to 1, then
    /// raised to the power 0.95 - level/110 as Marks describes.
    #[test]
    fn volume_levels_follow_the_measured_voltages() {
        const VOLTS: [f32; 16] = [
            1.147, 1.162, 1.169, 1.178, 1.192, 1.213, 1.238, 1.299, 1.336, 1.457, 1.573, 1.707,
            1.882, 2.06, 2.32, 2.58,
        ];
        for (level, volts) in VOLTS.iter().enumerate() {
            let scaled = (volts - VOLTS[0]) / (VOLTS[15] - VOLTS[0]);
            let adjusted = scaled.powf(0.95 - level as f32 / 110.0);
            assert!(
                (VOLUME[level] - adjusted).abs() < 2e-4,
                "level {level}: {} against {adjusted}",
                VOLUME[level]
            );
        }
    }

    #[test]
    fn reset_silences_the_chip_without_discarding_previous_audio() {
        let mut ay = Ay3_8910::new(32_000, 4_000, 8);
        ay.set_variant(Variant::Ym2149);
        ay.set_port_a_input_mask(0x7f);
        ay.set_port_b_input(0x5a);
        ay.select_register(7);
        ay.write_data(0x3f); // gate both generators off so volume is constant
        ay.select_register(8);
        ay.write_data(15);
        for _ in 0..11 {
            ay.tick();
        }
        assert_eq!(ay.samples_written, 1);
        let before_reset = ay.samples[0];
        assert!(before_reset > 0.0);
        let phase = ay.sample_error;

        ay.reset();

        assert_eq!(*ay.registers(), [0; 16]);
        assert_eq!(ay.selected_register(), 0);
        assert_eq!(ay.output(), 0.0);
        assert_eq!(ay.variant(), Variant::Ym2149);
        ay.select_register(14);
        assert_eq!(ay.read_data(), 0x7f);
        ay.select_register(15);
        assert_eq!(ay.read_data(), 0x5a);
        assert_eq!(ay.sample_error, phase);
        for _ in 0..13 {
            ay.tick();
        }
        let mut output = [0.0; 8];
        ay.end_frame(&mut output);
        assert_eq!(output[0], before_reset);
        assert!(output[1] > 0.0 && output[1] < before_reset);
        assert_eq!(output[2], 0.0);
    }

    /// Three tones at different pitches and volumes.
    fn three_tones(ay: &mut Ay3_8910) {
        for (reg, value) in [
            (0, 40),
            (2, 90),
            (4, 170),
            (7, 0x38),
            (8, 15),
            (9, 12),
            (10, 9),
        ] {
            ay.select_register(reg);
            ay.write_data(value);
        }
    }

    fn frame(ay: &mut Ay3_8910) -> Vec<f32> {
        for _ in 0..35_468 {
            ay.tick();
        }
        let mut out = vec![0.0; 960];
        ay.end_frame(&mut out);
        out
    }

    #[test]
    fn recorded_channels_add_up_to_the_mix() {
        let mut plain = Ay3_8910::new(1_773_400, 48_000, 960);
        let mut ay = Ay3_8910::new(1_773_400, 48_000, 960);
        assert!(ay.channel_samples(0).is_empty());
        ay.record_channels(true);
        three_tones(&mut plain);
        three_tones(&mut ay);
        for _ in 0..3 {
            let mix = frame(&mut ay);
            assert_eq!(mix, frame(&mut plain), "recording changes nothing");
            for (index, sample) in mix.iter().enumerate() {
                let sum: f32 = (0..3).map(|ch| ay.channel_samples(ch)[index]).sum();
                assert!((sum / 3.0 - sample).abs() < 1e-5);
            }
        }
        assert!(ay.channel_samples(3).is_empty());
    }

    #[test]
    fn a_muted_channel_leaves_the_mix_but_keeps_running() {
        let mut plain = Ay3_8910::new(1_773_400, 48_000, 960);
        let mut ay = Ay3_8910::new(1_773_400, 48_000, 960);
        ay.record_channels(true);
        three_tones(&mut plain);
        three_tones(&mut ay);
        ay.set_channel_muted(0, true);
        ay.set_channel_muted(2, true);
        ay.set_channel_muted(9, true);
        for (index, sample) in frame(&mut ay).iter().enumerate() {
            assert!((ay.channel_samples(1)[index] / 3.0 - sample).abs() < 1e-6);
        }
        assert!(ay.channel_samples(0).iter().any(|&sample| sample > 0.9));
        frame(&mut plain);
        ay.set_channel_muted(0, false);
        ay.set_channel_muted(2, false);
        assert_eq!(frame(&mut ay), frame(&mut plain));
    }

    #[test]
    fn register_read_write() {
        let mut ay = Ay3_8910::new(1_773_400, 44100, 882);
        ay.select_register(0);
        ay.write_data(0xAB);
        assert_eq!(ay.read_data(), 0xAB);

        // Coarse register is 4-bit
        ay.select_register(1);
        ay.write_data(0xFF);
        assert_eq!(ay.read_data(), 0x0F);
    }

    #[test]
    fn noise_period_masked() {
        let mut ay = Ay3_8910::new(1_773_400, 44100, 882);
        ay.select_register(6);
        ay.write_data(0xFF);
        assert_eq!(ay.read_data(), 0x1F);
    }

    #[test]
    fn silent_by_default() {
        let mut ay = Ay3_8910::new(1_773_400, 44100, 882);
        // Mixer defaults to 0: all tone and noise enabled (active low = enabled)
        // But volume defaults to 0, so output should be silent
        for _ in 0..1000 {
            ay.tick();
        }
        let mut out = vec![0.0f32; 882];
        ay.end_frame(&mut out);
        let max = out.iter().cloned().fold(0.0f32, f32::max);
        assert!(max < 0.01, "expected silence, got max={}", max);
    }

    #[test]
    fn tone_produces_output() {
        let mut ay = Ay3_8910::new(1_773_400, 44100, 882);
        // Channel A: period = 100, volume = 15
        ay.select_register(0);
        ay.write_data(100); // Fine tune
        ay.select_register(1);
        ay.write_data(0); // Coarse tune
        ay.select_register(7);
        ay.write_data(0x3E); // Enable tone A only (bit 0 = 0)
        ay.select_register(8);
        ay.write_data(15); // Volume A = max

        // Tick for a frame's worth of AY clocks (~35,000)
        for _ in 0..35_000 {
            ay.tick();
        }
        let mut out = vec![0.0f32; 882];
        ay.end_frame(&mut out);
        let max = out.iter().cloned().fold(0.0f32, f32::max);
        assert!(max > 0.1, "expected audible output, got max={}", max);
    }

    #[test]
    fn selected_register_and_registers_expose_full_state() {
        let mut ay = Ay3_8910::new(1_773_400, 44100, 882);
        // Default state: register 0 selected, all 16 zeroed.
        assert_eq!(ay.selected_register(), 0);
        assert_eq!(ay.registers(), &[0u8; 16]);

        // Write distinct values into a few registers and confirm the
        // borrow returns the masked values (coarse tone clipped to 4 bits).
        ay.select_register(0);
        ay.write_data(0xAB); // fine tone A — full 8 bits preserved
        ay.select_register(1);
        ay.write_data(0xFF); // coarse tone A — clipped to 0x0F
        ay.select_register(7);
        ay.write_data(0x3E); // mixer
        ay.select_register(13);
        ay.write_data(0x09); // envelope shape

        assert_eq!(ay.selected_register(), 13);
        let regs = ay.registers();
        assert_eq!(regs[0], 0xAB);
        assert_eq!(regs[1], 0x0F);
        assert_eq!(regs[7], 0x3E);
        assert_eq!(regs[13], 0x09);
        // Untouched registers remain zero.
        assert_eq!(regs[2], 0x00);
    }

    #[test]
    fn detection_pattern_works() {
        // Mimics what Signal Part 3 does: write to register, read back
        let mut ay = Ay3_8910::new(1_773_400, 44100, 882);
        ay.select_register(8); // Volume A register
        ay.write_data(0x08); // Write a value
        let val = ay.read_data();
        assert_eq!(
            val & 0x0F,
            0x08,
            "AY detection should read back the written value"
        );
    }

    #[test]
    fn port_a_input_mask_defaults_to_no_pull() {
        // Default mask is 0xFF — chips with no external wiring should
        // behave as before this configurability landed: read back the
        // stored value unchanged.
        let mut ay = Ay3_8910::new(1_773_400, 44100, 882);
        ay.select_register(7);
        ay.write_data(0xFF); // port A = output mode
        ay.select_register(14);
        ay.write_data(0x42);
        assert_eq!(ay.read_data(), 0x42);
    }

    #[test]
    fn sinclair_128k_port_a_pull_returns_bf_for_register_14() {
        // With the Sinclair 128K wiring (port A pull = 0xBF, CTS pin
        // tied low at bit 6), reading R14 must reflect the pull no
        // matter what was written. This is the difference late-Ocean
        // loaders use to detect "real 128K". Matches FUSE behaviour
        // at `peripherals/sound/ay.c:ay_registerport_read`.
        let mut ay = Ay3_8910::new(1_773_400, 44100, 882);
        ay.set_port_a_input_mask(0xBF);

        // Output mode (r7 bit 6 = 1): chip drives the pin, board pulls
        // AND with the driven value. Writing 0xFF reads back as 0xBF.
        ay.select_register(7);
        ay.write_data(0xFF);
        ay.select_register(14);
        ay.write_data(0xFF);
        assert_eq!(
            ay.read_data(),
            0xBF,
            "output-mode read should mask driven value with board pull"
        );

        // Input mode (r7 bit 6 = 0): pin reads the board pull directly,
        // independent of whatever the register held.
        ay.select_register(7);
        ay.write_data(0x3F); // bit 6 = 0
        ay.select_register(14);
        assert_eq!(
            ay.read_data(),
            0xBF,
            "input-mode read should return the board pull directly"
        );
    }

    #[test]
    fn both_io_ports_resolve_external_pins_without_changing_their_latches() {
        let mut ay = Ay3_8910::new(1_773_400, 44100, 882);
        for output in [false, true] {
            ay.select_register(7);
            ay.write_data(if output { 0xC0 } else { 0 });
            for data in 0..=u8::MAX {
                for reg in [14, 15] {
                    ay.select_register(reg);
                    ay.write_data(data);
                }
                for external in 0..=u8::MAX {
                    ay.set_port_a_input_mask(external);
                    ay.set_port_b_input(external);
                    ay.select_register(14);
                    let port_a = ay.read_data();
                    ay.select_register(15);
                    let port_b = ay.read_data();
                    assert_eq!(
                        port_b, port_a,
                        "identical pins and latches: output={output}, data={data:02x}, external={external:02x}"
                    );
                    assert_eq!(port_b, if output { data & external } else { external });
                    assert_eq!(ay.port_a_output(), data);
                    assert_eq!(ay.port_b_output(), data);
                }
            }
        }
    }

    /// Measure the steady-state input-clock interval between successive changes
    /// of `value(&ay)`, ignoring the first (startup) gap. `ticks` must be long
    /// enough to see several changes.
    fn steady_state_gap<T: PartialEq + Copy>(
        ay: &mut Ay3_8910,
        ticks: usize,
        mut value: impl FnMut(&Ay3_8910) -> T,
    ) -> usize {
        let mut last = value(ay);
        let mut gaps = Vec::new();
        let mut since = 0usize;
        for _ in 0..ticks {
            ay.tick();
            since += 1;
            let now = value(ay);
            if now != last {
                gaps.push(since);
                since = 0;
                last = now;
            }
        }
        assert!(gaps.len() >= 3, "expected several changes, got {gaps:?}");
        // Every steady-state gap must be identical.
        for &g in &gaps[2..] {
            assert_eq!(g, gaps[1], "non-uniform gaps: {gaps:?}");
        }
        gaps[1]
    }

    #[test]
    fn noise_lfsr_advances_every_16_np_ticks() {
        // #153: the noise LFSR advances at f_clock/(16·NP) — the /8 internal
        // prescaler times a /2 noise prescale. Clocking it every 8·NP made noise
        // an octave too bright. Confirm the rate scales as 16·NP, not 8·NP.
        for np in [1u8, 3, 5] {
            let mut ay = Ay3_8910::new(1_773_400, 44100, 882);
            ay.select_register(6);
            ay.write_data(np);
            let gap = steady_state_gap(&mut ay, 64 * usize::from(np), |ay| ay.noise_lfsr);
            assert_eq!(
                gap,
                16 * usize::from(np),
                "noise should advance every 16·NP ticks (NP={np})"
            );
        }
    }

    #[test]
    fn envelope_steps_every_16_ep_ticks() {
        // #152: the envelope steps every 16·EP input clocks — the /8 prescaler
        // times the AY-3-8910's /2 prescale. Stepping every 8·EP played
        // every volume envelope an octave too fast.
        for ep in [1u8, 2, 4] {
            let mut ay = Ay3_8910::new(1_773_400, 44100, 882);
            ay.select_register(11);
            ay.write_data(ep); // envelope period fine
            ay.select_register(12);
            ay.write_data(0); // envelope period coarse → EP = ep
            ay.select_register(13);
            ay.write_data(0x08); // continuous ramp-down: steps forever, Continue=1
            let gap = steady_state_gap(&mut ay, 64 * usize::from(ep), |ay| ay.env_level);
            assert_eq!(
                gap,
                16 * usize::from(ep),
                "envelope should step every 16·EP ticks (EP={ep})"
            );
        }
    }

    fn write(ay: &mut Ay3_8910, reg: u8, value: u8) {
        ay.select_register(reg);
        ay.write_data(value);
    }

    /// Internal clocks (eight input clocks each) until `value` next changes.
    fn clocks_to_change<T: PartialEq>(
        ay: &mut Ay3_8910,
        mut value: impl FnMut(&Ay3_8910) -> T,
    ) -> usize {
        let before = value(ay);
        (1..100_000)
            .find(|_| {
                ay.run(8);
                value(ay) != before
            })
            .expect("the value changes")
    }

    /// Both chips, with a tone period of 100 and the envelope and noise idle,
    /// just after tone A has changed.
    fn at_a_tone_edge() -> [Ay3_8910; 2] {
        [Variant::Ay3_8910, Variant::Ym2149].map(|variant| {
            let mut ay = Ay3_8910::new(1_773_400, 44_100, 882);
            ay.set_variant(variant);
            write(&mut ay, 0, 100);
            clocks_to_change(&mut ay, |ay| ay.tone_output[0]);
            ay
        })
    }

    /// The counters count up and compare, so the time a count has already run
    /// stays run when its period changes.
    #[test]
    fn a_new_tone_period_applies_to_the_count_in_progress() {
        // (clocks run so far, new period, clocks still to go)
        for (run, period, left) in [
            (40, 300, 260), // longer: the count is stretched
            (40, 60, 20),   // shorter, not yet reached
            (40, 41, 1),    // reached at the next clock
            (40, 40, 1),    // the count so far
            (40, 30, 1),    // already passed
            (40, 1, 1),
            (40, 0, 1),
            (99, 300, 201), // the last clock of the count
            (99, 100, 1),
            (99, 50, 1),
            (0, 50, 50), // the first
            (0, 0, 1),
        ] {
            for mut ay in at_a_tone_edge() {
                ay.run(8 * run);
                write(&mut ay, 0, period as u8);
                write(&mut ay, 1, (period >> 8) as u8);
                let gap = clocks_to_change(&mut ay, |ay| ay.tone_output[0]);
                assert_eq!(gap, left, "{run} clocks, then {period}");
                let gap = clocks_to_change(&mut ay, |ay| ay.tone_output[0]);
                assert_eq!(gap, period.max(1), "the count after");
            }
        }
    }

    /// The fine and coarse registers are two writes. A period that is briefly
    /// too short does no harm if the chip doesn't count in between.
    #[test]
    fn a_period_written_in_two_halves_keeps_its_count() {
        for mut ay in at_a_tone_edge() {
            write(&mut ay, 1, 2); // 612
            ay.run(8 * 500);
            write(&mut ay, 1, 0); // 100, already passed
            write(&mut ay, 1, 3); // 868
            let gap = clocks_to_change(&mut ay, |ay| ay.tone_output[0]);
            assert_eq!(gap, 868 - 500);
        }
    }

    #[test]
    fn a_new_noise_period_applies_to_the_count_in_progress() {
        for (run, period, left) in [(10, 31, 21), (10, 12, 2), (10, 5, 1), (10, 0, 1)] {
            let mut ay = Ay3_8910::new(1_773_400, 44_100, 882);
            write(&mut ay, 6, 20);
            clocks_to_change(&mut ay, |ay| ay.noise_prescale);
            ay.run(8 * run);
            write(&mut ay, 6, period);
            let gap = clocks_to_change(&mut ay, |ay| ay.noise_prescale);
            assert_eq!(gap, left, "{run} clocks, then {period}");
        }
    }

    #[test]
    fn a_new_envelope_period_applies_to_the_count_in_progress() {
        for (run, period, left) in [(40, 300_u16, 260), (40, 60, 20), (40, 30, 1), (40, 0, 1)] {
            let mut ay = Ay3_8910::new(2_000_000, 44_100, 882);
            ay.set_variant(Variant::Ym2149);
            write(&mut ay, 11, 100);
            write(&mut ay, 13, 8);
            clocks_to_change(&mut ay, Ay3_8910::envelope_level);
            ay.run(8 * run);
            write(&mut ay, 11, period as u8);
            write(&mut ay, 12, (period >> 8) as u8);
            let gap = clocks_to_change(&mut ay, Ay3_8910::envelope_level);
            assert_eq!(gap, left, "{run} clocks, then {period}");
        }
    }

    /// Writing the shape starts a whole first step, whatever the envelope was
    /// doing: 16 clocks times the period on the AY-3-8910, 8 on the YM2149.
    #[test]
    fn the_first_envelope_step_lasts_as_long_as_the_others() {
        for (variant, counts) in [(Variant::Ay3_8910, 2), (Variant::Ym2149, 1)] {
            for shape in 0..16 {
                for period in [0, 1, 2, 9] {
                    for run in [0, 3, 50] {
                        let mut ay = Ay3_8910::new(2_000_000, 44_100, 882);
                        ay.set_variant(variant);
                        write(&mut ay, 11, period);
                        write(&mut ay, 13, 10);
                        ay.run(8 * run);
                        write(&mut ay, 13, shape);
                        let step = counts * usize::from(period.max(1));
                        for _ in 0..3 {
                            let gap = clocks_to_change(&mut ay, Ay3_8910::envelope_level);
                            assert_eq!(gap, step, "{variant:?}, shape {shape}, period {period}");
                        }
                    }
                }
            }
        }
    }

    /// Written by 0.6.7, which counted down and read a new period only on
    /// running out. Its counters mean the same here, so each count under way
    /// ends when it would have.
    const SAVED_BY_0_6_7: &str = r#"{"regs":[200,1,77,0,10,0,9,48,15,16,9,30,0,14,0,0],
        "selected":4,"tone_counter":[134,75,26],"tone_output":[true,true,false],
        "noise_counter":8,"noise_output":false,"noise_lfsr":65552,"noise_prescale":false,
        "env_counter":26,"env_att":false,"env_holding":false,"env_level":10,
        "env_prescale":false,"prescaler":0,"sample_accum":1.0581,"sample_ticks":19,
        "sample_error":872200,"ay_clock_hz":1773400,"sample_rate":44100,
        "samples":[0.07695607],"samples_written":1,"port_a_input_mask":255,
        "port_b_input":255}"#;

    #[test]
    fn a_save_from_a_release_that_counted_down_carries_on() {
        let saved: Ay3_8910 = serde_json::from_str(SAVED_BY_0_6_7).expect("loads");
        let periods = [456, 77, 10];
        for (ch, left) in [135, 76, 27].into_iter().enumerate() {
            let mut ay = saved.clone();
            let gap = clocks_to_change(&mut ay, |ay| ay.tone_output[ch]);
            assert_eq!(gap, left, "channel {ch}, the count under way");
            let gap = clocks_to_change(&mut ay, |ay| ay.tone_output[ch]);
            assert_eq!(gap, periods[ch], "channel {ch}, the next");
        }
        let gap = clocks_to_change(&mut saved.clone(), |ay| ay.noise_prescale);
        assert_eq!(gap, 9, "noise");
        let gap = clocks_to_change(&mut saved.clone(), Ay3_8910::envelope_level);
        assert_eq!(gap, 27, "envelope");
    }

    /// The dedup-consecutive sequence of envelope levels a shape produces, one
    /// entry per step (EP=1 so each step is a fixed interval), starting from the
    /// level set by the R13 write.
    fn envelope_level_sequence(shape: u8, ticks: usize) -> Vec<u8> {
        let mut ay = Ay3_8910::new(1_773_400, 44100, 882);
        ay.select_register(11);
        ay.write_data(1); // envelope period fine = 1
        ay.select_register(12);
        ay.write_data(0);
        ay.select_register(13);
        ay.write_data(shape);
        let mut seq = vec![ay.env_level];
        for _ in 0..ticks {
            ay.tick();
            if *seq.last().expect("the sequence is non-empty") != ay.env_level {
                seq.push(ay.env_level);
            }
        }
        seq
    }

    #[test]
    fn envelope_shape_10_makes_a_triangle() {
        // #154: \/\/ — decay to 0, then *ramp* back up (not jump), proving the
        // alternation survives. The old code reset the step each pass and decayed
        // forever. Distinguish the triangle from the sawtooth (shape 8) by the
        // step *after* hitting 0: a triangle rises to 1, a sawtooth jumps to 15.
        let seq = envelope_level_sequence(0x0A, 1000);
        assert_eq!(seq[0], 15, "shape 10 starts at max (decay first): {seq:?}");
        let zero = seq.iter().position(|&l| l == 0).expect("should reach 0");
        assert_eq!(
            seq[zero + 1],
            1,
            "shape 10 should ramp up, not jump: {seq:?}"
        );
        assert!(
            seq[zero..].contains(&15),
            "shape 10 should climb back to 15: {seq:?}"
        );
    }

    #[test]
    fn envelope_shape_14_makes_a_triangle() {
        // #154: /\/\ — attack to 15, then ramp back down.
        let seq = envelope_level_sequence(0x0E, 1000);
        assert_eq!(seq[0], 0, "shape 14 starts at 0 (attack first): {seq:?}");
        let top = seq.iter().position(|&l| l == 15).expect("should reach 15");
        assert_eq!(
            seq[top + 1],
            14,
            "shape 14 should ramp down, not jump: {seq:?}"
        );
        assert!(
            seq[top..].contains(&0),
            "shape 14 should fall back to 0: {seq:?}"
        );
    }

    #[test]
    fn envelope_shapes_11_and_13_hold_at_max() {
        // #155: \¯¯¯ and /¯¯¯ — one sweep, then hold at 15. The old inverted
        // closed form held them at 0 (silence).
        for shape in [0x0Bu8, 0x0D] {
            let seq = envelope_level_sequence(shape, 1200);
            assert_eq!(
                *seq.last().expect("the sequence is non-empty"),
                15,
                "shape {shape:#04x} should hold at max: {seq:?}"
            );
        }
    }

    #[test]
    fn envelope_shapes_9_and_15_hold_at_zero() {
        // The Continue+Hold counterparts that settle to silence.
        for shape in [0x09u8, 0x0F] {
            let seq = envelope_level_sequence(shape, 1200);
            assert_eq!(
                *seq.last().expect("the sequence is non-empty"),
                0,
                "shape {shape:#04x} should hold at 0: {seq:?}"
            );
        }
    }

    #[test]
    fn envelope_continue_zero_shapes_fall_and_hold_at_zero() {
        // Continue=0 (shapes 0-7): a single ramp either way, then silence — the
        // reference's "fall and hold at 0".
        for shape in 0u8..8 {
            let seq = envelope_level_sequence(shape, 1200);
            assert_eq!(
                *seq.last().expect("the sequence is non-empty"),
                0,
                "shape {shape:#04x} should hold at 0: {seq:?}"
            );
        }
    }

    #[test]
    fn envelope_shape_8_repeats_a_falling_sawtooth() {
        // \\\\ — decay 15→0, jump back to 15, repeat (the alternate-free repeat).
        let seq = envelope_level_sequence(0x08, 1000);
        let zero = seq.iter().position(|&l| l == 0).expect("should reach 0");
        assert_eq!(
            seq[zero + 1],
            15,
            "shape 8 should jump back to 15, not ramp: {seq:?}"
        );
    }

    /// One full sawtooth (shape 8) cycle's length in ticks, and the distinct
    /// levels it passes through.
    fn sawtooth(variant: Variant) -> (usize, usize) {
        let mut ay = Ay3_8910::new(2_000_000, 44_100, 882);
        ay.set_variant(variant);
        ay.select_register(11);
        ay.write_data(1);
        ay.select_register(13);
        ay.write_data(0x08);
        let top = ay.envelope_level();
        let mut levels = std::collections::BTreeSet::new();
        // Tick counts at which the level returns to the top.
        let mut returns = Vec::new();
        let mut previous = top;
        let mut ticks = 0;
        while returns.len() < 2 {
            ay.tick();
            ticks += 1;
            levels.insert(ay.envelope_level());
            if ay.envelope_level() == top && previous != top {
                returns.push(ticks);
            }
            previous = ay.envelope_level();
        }
        (returns[1] - returns[0], levels.len())
    }

    #[test]
    fn the_ym2149_envelope_has_32_steps_over_the_same_period() {
        let (ay_ticks, ay_levels) = sawtooth(Variant::Ay3_8910);
        let (ym_ticks, ym_levels) = sawtooth(Variant::Ym2149);
        assert_eq!(ay_levels, 16);
        assert_eq!(ym_levels, 32);
        assert_eq!(ay_ticks, ym_ticks, "the envelope period is unchanged");
    }

    #[test]
    fn ym2149_fixed_volumes_sit_on_odd_dac_levels() {
        let mut ay = Ay3_8910::new(2_000_000, 44_100, 882);
        ay.set_variant(Variant::Ym2149);
        assert_eq!(ay.variant(), Variant::Ym2149);
        ay.select_register(7);
        ay.write_data(0x3F); // tone and noise off: channels stay high
        ay.select_register(8);
        ay.write_data(15);
        assert!((ay.output() - YM_VOLUME[31] / 3.0).abs() < 1e-6);
        ay.write_data(1);
        assert!((ay.output() - YM_VOLUME[3] / 3.0).abs() < 1e-6);
        ay.write_data(0);
        assert_eq!(ay.output(), 0.0);
        assert!(
            (YM_VOLUME[29] / YM_VOLUME[31] - 0.7079).abs() < 1e-3,
            "3 dB per fixed step"
        );
    }

    #[test]
    fn the_variant_is_not_serialised() {
        let ay = Ay3_8910::new(2_000_000, 44_100, 4);
        let mut ym = Ay3_8910::new(2_000_000, 44_100, 4);
        ym.set_variant(Variant::Ym2149);
        let ay_json = serde_json::to_string(&ay).expect("serde round trip");
        assert_eq!(
            serde_json::to_string(&ym).expect("serde round trip"),
            ay_json
        );
        let back: Ay3_8910 = serde_json::from_str(&ay_json).expect("serde round trip");
        assert_eq!(back.variant(), Variant::Ay3_8910);
    }
}
