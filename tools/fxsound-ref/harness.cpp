// Runs audio through FxSound's real engine via its public DfxDsp API, the way
// FxController drives it. Extended from FxSound's own golden harness
// (web/dsp-tutorial/tests/golden/harness.cpp) with sample rate, channel count, band
// count and band frequencies.
//
//   harness in.f32 out.f32 [key=value ...]
//
// in/out are raw interleaved float32. Keys (defaults): rate=44100 ch=2 frames=441
// bands=10 freqs=a,b,... gains=a,b,... q=1 mg=0 bal=0 norm=0 vl=0
// fid=0 amb=0 sur=0 dyn=0 bass=0 power=1 eq=1
#include <unistd.h>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <map>
#include <string>
#include <vector>
#include "DfxDsp.h"

static std::map<std::string, std::string> kv;

static float num(const char* k, float def) {
    auto it = kv.find(k);
    return it == kv.end() ? def : (float)atof(it->second.c_str());
}

static std::vector<float> list(const char* k) {
    std::vector<float> v;
    auto it = kv.find(k);
    if (it == kv.end()) return v;
    std::string s = it->second;
    size_t pos = 0;
    while (pos <= s.size()) {
        size_t c = s.find(',', pos);
        v.push_back((float)atof(s.substr(pos, c == std::string::npos ? std::string::npos : c - pos).c_str()));
        if (c == std::string::npos) break;
        pos = c + 1;
    }
    return v;
}

int main(int argc, char** argv) {
    if (argc < 3) { fprintf(stderr, "usage: harness in.f32 out.f32 key=value...\n"); return 1; }
    for (int i = 3; i < argc; i++) {
        const char* eq = strchr(argv[i], '=');
        if (eq) kv[std::string(argv[i], eq - argv[i])] = std::string(eq + 1);
    }
    FILE* fi = fopen(argv[1], "rb");
    if (!fi) { fprintf(stderr, "cannot open input\n"); return 1; }
    fseek(fi, 0, SEEK_END); long bytes = ftell(fi); fseek(fi, 0, SEEK_SET);
    std::vector<float> in(bytes / sizeof(float));
    if (fread(in.data(), sizeof(float), in.size(), fi) != in.size()) return 1;
    fclose(fi);
    std::vector<float> out(in.size(), 0.0f);

    const int channels = (int)num("ch", 2);
    const int rate = (int)num("rate", 44100);
    const int frames = (int)num("frames", 441);
    const int bands = (int)num("bands", 10);

    DfxDsp dsp;
    dsp.setSignalFormat(32, channels, rate, 32);
    dsp.powerOn(num("power", 1) != 0);
    dsp.eqOn(num("eq", 1) != 0);
    // Start from a known EQ: zero all 31 sections, then pick the band count.
    dsp.setNumBands(31);
    for (int b = 0; b < 31; b++) dsp.setEqBandBoostCut(b, 0.0f);
    dsp.setNumBands(bands);
    // Filter Q resets every band to its default frequency, so it comes before freqs.
    dsp.setFilterQ(num("q", 1.0f));
    std::vector<float> freqs = list("freqs");
    for (int b = 0; b < (int)freqs.size() && b < bands; b++) dsp.setEqBandFrequency(b, freqs[b]);
    std::vector<float> gains = list("gains");
    for (int b = 0; b < bands; b++) dsp.setEqBandBoostCut(b, b < (int)gains.size() ? gains[b] : 0.0f);
    dsp.setMasterGain(num("mg", 0));
    dsp.setBalance(num("bal", 0));
    dsp.setNormalization(num("norm", 0));
    dsp.setVolumeLeveling(num("vl", 0));
    dsp.setEffectValue(DfxDsp::Fidelity, num("fid", 0));
    dsp.setEffectValue(DfxDsp::Ambience, num("amb", 0));
    dsp.setEffectValue(DfxDsp::Surround, num("sur", 0));
    dsp.setEffectValue(DfxDsp::DynamicBoost, num("dyn", 0));
    dsp.setEffectValue(DfxDsp::Bass, num("bass", 0));

    const size_t total = in.size() / channels;
    std::vector<float> bin(frames * channels), bout(frames * channels);
    for (size_t f0 = 0; f0 < total; f0 += frames) {
        int n = (int)((total - f0) < (size_t)frames ? (total - f0) : frames);
        memcpy(bin.data(), &in[f0 * channels], n * channels * sizeof(float));
        dsp.processAudio((short int*)bin.data(), (short int*)bout.data(), n, 0);
        memcpy(&out[f0 * channels], bout.data(), n * channels * sizeof(float));
    }
    FILE* fo = fopen(argv[2], "wb");
    fwrite(out.data(), sizeof(float), out.size(), fo);
    fclose(fo);
    fflush(stdout);
    _exit(0);  // ~DfxDsp's preset-list teardown assumes Windows preset files
}
