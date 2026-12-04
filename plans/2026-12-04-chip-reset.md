# Reset the AY without losing host audio

1. In `crates/emu198x-gi-ay-3-8910/src/lib.rs`, return the registers, address latch and generators to their initial state when the host pulses RESET.
2. Test from an active tone with completed and partial output samples. Check reset restores the chip state while retaining sample timing, buffered sound, pin inputs and model selection.
3. Run workspace format, Clippy and tests. Use the new method in the Einstein software-reset regression.
