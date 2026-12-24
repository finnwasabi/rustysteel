# rustysteel-speech

Writes down what is said in a clip, for the subtitles in the editor. It is [whisper.cpp](https://github.com/ggml-org/whisper.cpp) v1.9.6 with a small program of our own around it, and runs on the graphics card through Vulkan or else on the processor. The window starts it when it is needed, so nothing of it is in memory otherwise.

It is built apart from the rest, because it needs CMake, Ninja, the Visual Studio build tools and the Vulkan SDK (only for building):

1. Get the source of whisper.cpp v1.9.6.
2. In a "x64 Native Tools" prompt with `VULKAN_SDK` set, run

```bat
cmake -S tools\speech -B <build>\speech\own -G Ninja -DCMAKE_BUILD_TYPE=Release -DWHISPER=<whisper.cpp>
ninja -C <build>\speech\own rustysteel-speech
```

The installer takes it from `<build>\speech\own`. For a run without the installer it has to lie beside `rustysteel-ui.exe`.

What it takes and says is written at the top of `speech.cpp`. The models are not part of it: the window downloads them on the first use, and checks them against the SHA-256 in `apps/rustysteel-ui/src/speech.rs`.
