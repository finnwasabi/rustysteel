# Blind listening test

1. Get the head measurements and pack them: `tools/hrtf-pack.py`. The packed file is already in `assets/hrtf`.
2. For each head to compare: `cargo run --release -p rustysteel-dsp --example surround -- dump D1 0 0.4 0.7 <folder>/D1.f32`
3. Optionally put the impulse responses of another renderer in `<folder>/baseline.npy` (channels x samples x ears, 48 kHz).
4. `python tools/listen/listen.py <folder>` and open http://127.0.0.1:8765 on the same computer.

Part 1 asks where a sound comes from, part 2 which version is best and worst. Sound goes straight to the chosen device.
