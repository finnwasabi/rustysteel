# Third party notices

## SADIE II head measurements (`assets/hrtf/sadie2.bin`)
Derived from the SADIE II Database, AudioLab, Department of Electronic Engineering, University of York.
Copyright 2018, University of York. Licensed under the Apache License, Version 2.0, http://www.apache.org/licenses/LICENSE-2.0.
Changes: only the horizontal ring is kept, resampled to 5 degree steps, stored as magnitude and delay (`tools/hrtf-pack.py`).
https://www.york.ac.uk/sadie-project/database.html

## open-gg

The calls that read and change the effect of an audio endpoint (`crates/audio/src/takeover.rs`) follow open-gg.

MIT License

Copyright (c) 2026 OpenGG contributors

Permission is hereby granted, free of charge, to any person obtaining a copy of this software and associated documentation files (the "Software"), to deal in the Software without restriction, including without limitation the rights to use, copy, modify, merge, publish, distribute, sublicense, and/or sell copies of the Software, and to permit persons to whom the Software is furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.

## Archivo (`apps/rustysteel-ui/web/fonts`)
Copyright 2020 The Archivo Project Authors (https://github.com/Omnibus-Type/Archivo).
Licensed under the SIL Open Font License, Version 1.1. The licence text is in `apps/rustysteel-ui/web/fonts/OFL.txt`.
## Anton (`apps/rustysteel-ui/web/fonts`)
Copyright 2020 The Anton Project Authors (https://github.com/googlefonts/AntonFont.git).
Licensed under the SIL Open Font License, Version 1.1. The licence text is in `apps/rustysteel-ui/web/fonts/OFL.txt`.
## DeepFilterNet (`assets/voice/dfn3-ll.bin`)
The weights of DeepFilterNet3, low latency version, by Hendrik Schroeter. Offered under the MIT License or the Apache License, Version 2.0; used here under the MIT License.
Changes: only the weights are kept, packed as 8 bit whole numbers and half floats (`tools/dfn-pack.py`). The code that runs them (`crates/dsp/src/net.rs`) is our own and follows the published network.
https://github.com/Rikorose/DeepFilterNet

MIT License

Copyright (c) 2021 Hendrik Schröter

Permission is hereby granted, free of charge, to any person obtaining a copy of this software and associated documentation files (the "Software"), to deal in the Software without restriction, including without limitation the rights to use, copy, modify, merge, publish, distribute, sublicense, and/or sell copies of the Software, and to permit persons to whom the Software is furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.

## Arctis Nova Pro Wireless protocol (`crates/headset`)

The USB HID reports and offsets for the SteelSeries Arctis Nova Pro Wireless base station (`crates/headset/src/protocol.rs`) follow the documented protocols of:

- [BaseDeck](https://github.com/OverbuiltWorks/BaseDeck) (MIT License)
- [NovaPanel](https://github.com/thibautgnt/NovaPanel) (MIT License)
- [HeadsetControl](https://github.com/Sapd/HeadsetControl) (GPL-3.0)

## Rust crates

The licences of the crates in the programs are in [THIRD_PARTY_CRATES.md](THIRD_PARTY_CRATES.md).
