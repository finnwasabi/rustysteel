# Voice work, notes for whoever continues (delete in the last commit)

## Known
- Mic path needs NO endpoint property change. The driver is a wire: what is rendered into the render endpoint "SteelSeries Sonar - Microphone" comes out of the capture endpoint of the same name at gain 1. Checked with `crates/audio/examples/wire.rs`.
- The effect on that capture endpoint (UniteFx) belongs to Soundpad, the user's own program. Never remove it.
- Sonar opens the real mic and the render end only while an app records from the virtual mic. Do the same: poll sessions of the capture endpoint. Hold off while SteelSeriesSonar writes to the render end.
- AI off disables nothing; AI on force disables the noise reduction panel. AI value v is an attenuation limit of 60 dB * v; slider position p = 100*10^((60v-60)/20). Gate -60..-10 dB step 0.1. Others 0..1 step 0.01.
- Order of panels: equaliser, AI noise cancelling, (noise reduction, noise gate), volume stabiliser. Chat the same without echo cancelling.

## Measured (69 files of VoiceBank-DEMAND, PESQ wideband / STOI / SI-SDR)
- noisy 1.927 / 0.904 / 7.9, RNNoise 2.185 / 0.902 / 12.7
- DeepFilterNet3 3.050 / 0.931 / 19.0, 40 ms delay
- DeepFilterNet3 low latency 2.954 / 0.938 / 18.8, 20 ms delay. PICKED. With GRU weights as int8 per row 2.961 / 0.938 / 18.8, about 9.6 MB
- DeepFilterNet2 low latency 2.812 / 0.925 / 15.9, 20 ms delay
- The stage thresholds of libDF (-10/30/20) cost a lot of quality (2.04): never skip stages.

## Next
1. `tools/dfn-pack.py` (still written for the normal model) for the low latency one, own inference in `crates/dsp/src/net.rs`, sound around it in `clean.rs`.
2. Noise reduction, impact, gate, stabiliser, voice chain; also for the chat channel.
3. Engine mic path with lowest delay (IAudioClient3), clock drift held by resampling, delay measured, Sonar's own delay measured by recording both mics in memory.
4. Config, IPC, hotkeys, UI (mic strip at the right, Mic tab, panels), mic test, hear yourself, echo cancelling.
Temp files: D:/rustysteel-agents/voice-tmp (delete at the end).
