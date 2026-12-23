# if-dsp

Signal processing for the 12 kHz IF that a TH-D75 sends over USB audio. No I/O,
no `Instant::now()`, no threads.

## Rules

- `process` clears the output of the caller and allocates only when a block is
  longer than all before it. A step of a filter and the gain control allocate
  nothing, and `SpectrumEstimator` allocates only in `new`.
- Filters turn their history by one place and add up with `zip`, without slice
  indexing. Never add an expectation for `indexing_slicing` or `unwrap_used` in
  filter code. An expectation for a numeric cast says how the value is rounded.
- A tone of the amplitude 1 in the IF gives audio of about 1 in SSB and CW,
  before the gain control: mixing halves it and the demodulator doubles it. The
  audio of AM follows the carrier and the depth of the modulation.
- `SpectrumEstimator` keeps the scratch memory of `get_inplace_scratch_len` and
  uses `process_with_scratch`. Never switch to `Fft::process`, which allocates.
  At most one segment waits in it, however much is fed.
- Rates, frequencies, widths, numbers of coefficients, factors and FFT sizes
  come in as checked types, and the fields of the settings stay private. A
  change of mode or filter builds the new filter first and only then replaces
  the old one.
- Users import `if_dsp::Complex32`, which is
  `rustfft::num_complex::Complex32`. The type of their own `num-complex` may be
  another one.
- `demod`, `fir` and `resample` are not re-exported at the root. Name them with
  their module.
- All tests are in the modules and use calculated signals, measured with
  `goertzel`: no hardware, no recordings.
