# Where this code comes from

We checked `emu198x-gi-ay-3-8910` and `emu198x-gi-ay-3-8912` on 24 December
2026, before moving them from GPL-2.0-or-later to MIT OR Apache-2.0.

**What we read:** all of the 8910 crate except half of its write logger, and
half of the 8912 crate, which only passes calls on. The envelope code had been
written to match XRoar's `ay891x.c` (GPL-3.0-or-later) as well as the manual, so
it has been replaced, by a writer who worked only from the manual. We found
nothing else taken from a copyleft program.

**Where its facts come from:** General Instrument's AY-3-8910 data manual;
Matthew Westcott's voltage measurements, with Russell Marks's adjustment, which
they published for anyone to use. What the Sinclair 128K reads from port A is
known to us from Fuse. That is a fact, not code.

**Added on 2 January 2027:** how the counters take a new period, and how long
the first envelope step lasts. Those facts come from the die schematic by
deathsoft and lvd, and from Nicolas Pomarède's measurements of an Atari STF,
published in Hatari's source. Both projects are copyleft. We took the facts and
wrote our own code; no line of either is here.

**How we compared them:** the old and new envelopes gave the same levels, sound
and saved states for all 16 shapes on both chips, over 3 million clock ticks.

That is a reader's judgement, not proof that the code is original, and we don't
claim a clean room: the code was written with the help of language models, which
may have seen other people's programs. Facts about hardware aren't code.

Versions published before the change keep the licence they came with.
