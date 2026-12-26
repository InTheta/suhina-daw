# M2 offline stereo meter cross-check

This Windows UI library test measures 12 deterministic 20-second stereo buffers. The native scan and FFmpeg 8.1.1 receive identical float32 PCM. FFmpeg's ebur128 summary rounds to 0.1. Each triplet below gives integrated loudness (LUFS), loudness range (LU) and true peak (dBTP). Differences are native minus FFmpeg.

| Fixture | Hz | Native | FFmpeg | Difference |
|---|---:|---:|---:|---:|
| bass | 44100 | -22.73253, 0.00000, -16.47033 | -22.7, 0.0, -16.5 | -0.03253, 0.00000, 0.02967 |
| left | 48000 | -10.96928, 0.00000, -7.95332 | -11.0, 0.0, -8.0 | 0.03072, 0.00000, 0.04668 |
| right | 44100 | -10.31817, 0.00000, -10.45763 | -10.3, 0.0, -10.5 | -0.01817, 0.00000, 0.04237 |
| opposite | 48000 | -2.68227, 0.00000, -6.02060 | -2.7, 0.0, -6.0 | 0.01773, 0.00000, -0.02060 |
| quiet | 48000 | -66.01409, 0.00000, -66.02060 | -66.0, 0.0, -66.0 | -0.01409, 0.00000, -0.02060 |
| intersample | 48000 | 4.17932, 0.00000, 0.82720 | 4.2, 0.0, 0.8 | -0.02068, 0.00000, 0.02720 |
| wide-rate | 96000 | -1.80905, 0.00000, -3.09711 | -1.8, 0.0, -3.1 | -0.00905, 0.00000, 0.00289 |
| step-down | 44100 | -11.38508, 12.04120, -7.95152 | -11.4, 12.0, -8.0 | 0.01492, 0.04120, 0.04848 |
| step-up | 48000 | -14.03589, 13.97940, -13.97940 | -14.0, 14.0, -14.0 | -0.03589, -0.02060, 0.02060 |
| relative-gate | 48000 | -20.96818, 4.76909, -19.99228 | -21.0, 4.8, -20.0 | 0.03182, -0.03091, 0.00772 |
| absolute-gate | 44100 | -60.05572, 3.91466, -59.99501 | -60.1, 3.9, -60.0 | 0.04428, 0.01466, 0.00499 |
| noise | 48000 | -16.68345, 6.05405, -8.32535 | -16.7, 6.0, -8.7 | 0.01655, 0.05405, 0.37465 |

The test limits are 0.1 LUFS, 0.5 LU and 0.2 dBTP, with a separate 0.5 dBTP limit for unfiltered white noise. Noise excites the transition band of the interpolation filter. This is a cross-check on synthetic inputs, not certification or a guaranteed ceiling for arbitrary signals.

## Findings

- Original absolute and relative gate transitions differed by 2.16 and 3.04 LU. The offline scanner now uses complete three-second windows every 100 ms, an absolute gate of −70 LUFS, a relative gate 20 LU below the mean power of surviving windows and nearest-rank 10th and 95th percentiles.
- The original noise peak measured −9.564 dBTP, against FFmpeg’s −8.7. A separate libsoxr run at 33-bit precision and 0.995 cutoff gave −7.685 dB at 4×, 8×, 16× and 32×. The disparity persists with denser sampling, indicating sensitivity to the filter. The scanner keeps the higher reading from the Rust ebur128 meter and Suhina’s 48-tap 4× resampler. The second estimate comes within 0.38 dB of FFmpeg and still reads about 0.64 dB below SoXR.
- This extra pass runs offline with fixed buffers of 2,048 input and 8,192 output samples and continuous per-channel filter state. The audio callback is unchanged.

## Reproduction

From studio-main with FFmpeg and libsoxr available, run

```sh
cargo test --locked -p suhina-ui --lib master::measure:: -- --include-ignored --nocapture --test-threads=1
```

The regular test suite compares the same samples with frozen FFmpeg readings without starting another process. The opt-in tests regenerate the reference values and run the separate oversampling study. See the reference.rs module under crates/ui/src/app/pressure/master/measure for the signal definitions.

## Measured cost

All seven focused tests passed in 35.30 seconds, including external references. Separate Windows dev-profile runs of frozen_meter on 240 seconds of synthetic stereo audio took 2.79 seconds before adding the second estimator and 14.12 seconds afterward. These include fixture generation and concurrent machine load. Expect substantially higher offline scan cost. No release performance measurement was made.
