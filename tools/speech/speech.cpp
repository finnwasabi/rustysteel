// Writes down what is said in sound files, with whisper.cpp. Started by the window for the subtitles of a clip.
//
//   rustysteel-speech <model> <voice finder> <vi|en> <gpu|cpu> <16 kHz mono 16 bit file>...
//
// Says on its output, one line each, with tabs between:
//   P  <part that is done, 0 to 1>
//   L  <number of the file>  <from, ms>  <to, ms>  <how sure, 0 to 1>  <text>
//
// whisper itself makes up words for silence and is vague about the times. So the voices are found first, and every utterance is
// read on its own.
#include "whisper.h"

#include <algorithm>
#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <fcntl.h>
#include <io.h>
#include <string>
#include <thread>
#include <vector>

static const int RATE = 16000;
// Letters in one line, and what is taken along around an utterance, in hundredths of a second
static const int LETTERS = 42, PAD = 12;

struct Part { int file; int from, to; }; // in samples
struct Word { std::string text; int64_t from, to; float sure; };

static std::string narrow(const wchar_t * w) {
    std::string out;
    for (; *w; w++) {
        uint32_t c = *w;
        if (c >= 0xd800 && c < 0xdc00 && w[1]) c = 0x10000 + ((c - 0xd800) << 10) + (*++w - 0xdc00);
        if (c < 0x80) out += (char) c;
        else if (c < 0x800) { out += (char) (0xc0 | c >> 6); out += (char) (0x80 | (c & 63)); }
        else if (c < 0x10000) { out += (char) (0xe0 | c >> 12); out += (char) (0x80 | (c >> 6 & 63)); out += (char) (0x80 | (c & 63)); }
        else { out += (char) (0xf0 | c >> 18); out += (char) (0x80 | (c >> 12 & 63)); out += (char) (0x80 | (c >> 6 & 63)); out += (char) (0x80 | (c & 63)); }
    }
    return out;
}

static int letters(const std::string & s) {
    return (int) std::count_if(s.begin(), s.end(), [](char c) { return (c & 0xc0) != 0x80; });
}

// Files with the head of 44 bytes that the window writes
static bool load(const wchar_t * path, std::vector<float> & to) {
    FILE * f = _wfopen(path, L"rb");
    if (!f) return false;
    fseek(f, 0, SEEK_END);
    const long size = ftell(f);
    fseek(f, 44, SEEK_SET);
    std::vector<int16_t> raw(size > 44 ? (size - 44) / 2 : 0);
    const size_t n = fread(raw.data(), 2, raw.size(), f);
    fclose(f);
    to.resize(n);
    for (size_t i = 0; i < n; i++) to[i] = raw[i] / 32768.0f;
    return true;
}

static void say(int file, const std::vector<Word> & line) {
    if (line.empty()) return;
    std::string text;
    float sure = 0;
    for (auto & w : line) { text += w.text; sure += w.sure; }
    for (auto & c : text) if (c == '\t' || c == '\n' || c == '\r') c = ' ';
    printf("L\t%d\t%lld\t%lld\t%.3f\t%s\n", file, (long long) line.front().from * 10, (long long) line.back().to * 10, sure / line.size(), text.c_str());
}

int wmain(int argc, wchar_t ** argv) {
    if (argc < 6) return 2;
    _setmode(_fileno(stdout), _O_BINARY);
    const std::string language = narrow(argv[3]);
    const bool gpu = wcscmp(argv[4], L"cpu") != 0;
    if (!gpu) _putenv("GGML_DISABLE_VULKAN=1"); // so that a PC without Vulkan does not even look for it
    const int threads = std::max(1, std::min(8, (int) std::thread::hardware_concurrency() / 2));

    std::vector<std::vector<float>> sounds(argc - 5);
    for (size_t i = 0; i < sounds.size(); i++) if (!load(argv[5 + i], sounds[i])) { fprintf(stderr, "cannot read a sound\n"); return 3; }

    // The voices. This is quick enough without the graphics card.
    std::vector<Part> parts;
    {
        auto p = whisper_vad_default_context_params();
        p.n_threads = threads;
        p.use_gpu = false;
        auto * v = whisper_vad_init_from_file_with_params(narrow(argv[2]).c_str(), p);
        if (!v) { fprintf(stderr, "cannot load the voice finder\n"); return 4; }
        auto how = whisper_vad_default_params();
        how.threshold = 0.5f;
        how.min_speech_duration_ms = 200;
        how.min_silence_duration_ms = 350;
        how.max_speech_duration_s = 14;
        how.speech_pad_ms = PAD * 10;
        for (size_t i = 0; i < sounds.size(); i++) {
            auto * s = whisper_vad_segments_from_samples(v, how, sounds[i].data(), (int) sounds[i].size());
            if (!s) continue;
            for (int k = 0; k < whisper_vad_segments_n_segments(s); k++) {
                const int from = std::max(0, (int) (whisper_vad_segments_get_segment_t0(s, k) * RATE / 100));
                const int to = std::min((int) sounds[i].size(), (int) (whisper_vad_segments_get_segment_t1(s, k) * RATE / 100));
                if (to - from > RATE / 5) parts.push_back({ (int) i, from, to });
            }
            whisper_vad_free_segments(s);
        }
        whisper_vad_free(v);
    }
    if (parts.empty()) return 0;

    auto cp = whisper_context_default_params();
    cp.use_gpu = gpu;
    auto * ctx = whisper_init_from_file_with_params(narrow(argv[1]).c_str(), cp);
    if (!ctx) { fprintf(stderr, "cannot load the model\n"); return 5; }

    for (size_t n = 0; n < parts.size(); n++) {
        const Part & at = parts[n];
        // Room around it, as in the sound it has learnt from
        std::vector<float> sound(RATE / 4, 0.0f);
        const auto & all = sounds[at.file];
        sound.insert(sound.end(), all.begin() + at.from, all.begin() + at.to);
        sound.resize(std::max(sound.size() + RATE / 4, (size_t) RATE * 3 / 2), 0.0f);
        // Quiet voices are read better when they are not.
        float top = 0;
        for (float v : sound) top = std::max(top, std::fabs(v));
        if (top > 0) for (float & v : sound) v *= std::min(0.7f / top, 20.0f);

        auto p = whisper_full_default_params(WHISPER_SAMPLING_BEAM_SEARCH);
        p.beam_search.beam_size = 5;
        p.n_threads = threads;
        p.language = language.c_str();
        p.no_context = true;
        // Its own times are vague, and the Vietnamese model has never learnt any and says nonsense when it is asked for them.
        p.no_timestamps = true;
        p.single_segment = true;
        p.suppress_nst = true;
        p.print_progress = p.print_realtime = p.print_timestamps = p.print_special = false;
        if (whisper_full(ctx, p, sound.data(), (int) sound.size()) != 0) { fprintf(stderr, "cannot read a voice\n"); return 6; }

        const int eot = whisper_token_eot(ctx);
        std::vector<Word> words;
        for (int s = 0; s < whisper_full_n_segments(ctx); s++) {
            if (whisper_full_get_segment_no_speech_prob(ctx, s) > 0.8f) continue;
            for (int t = 0; t < whisper_full_n_tokens(ctx, s); t++) {
                const auto d = whisper_full_get_token_data(ctx, s, t);
                if (d.id >= eot) continue;
                const std::string text = whisper_full_get_token_text(ctx, s, t);
                // A letter can lie in two tokens, so they are only joined here.
                if (words.empty() || (!text.empty() && text[0] == ' ')) words.push_back({ text, 0, 0, d.p });
                else { auto & w = words.back(); w.text += text; w.sure = std::min(w.sure, d.p); }
            }
        }
        // An utterance has no long pause, so its words are as long as they are written.
        const int64_t start = (int64_t) at.from * 100 / RATE + PAD, end = (int64_t) at.to * 100 / RATE - PAD;
        int all_letters = 0, done = 0;
        for (auto & w : words) all_letters += letters(w.text);
        for (auto & w : words) {
            w.from = start + (end - start) * done / std::max(1, all_letters);
            done += letters(w.text);
            w.to = start + (end - start) * done / std::max(1, all_letters);
        }
        // One line for each sentence, or some of about the same length for a long one
        for (size_t a = 0; a < words.size();) {
            size_t b = a;
            int long_ = 0, used = 0;
            for (bool more = true; more && b < words.size(); b++) {
                long_ += letters(words[b].text);
                more = words[b].text.empty() || !strchr(".?!", words[b].text.back());
            }
            const int lines = (long_ + LETTERS - 1) / LETTERS;
            std::vector<Word> line;
            for (int now = 0; a < b; a++) {
                const int n = letters(words[a].text), at_line = lines ? (used + n / 2) * lines / std::max(1, long_) : 0;
                if (at_line != now) { say(at.file, line); line.clear(); now = at_line; }
                used += n;
                line.push_back(words[a]);
            }
            say(at.file, line);
        }
        printf("P\t%.3f\n", (n + 1) / (double) parts.size());
        fflush(stdout);
    }
    whisper_free(ctx);
    return 0;
}
