// SPDX-License-Identifier: GPL-3.0-or-later
#include "SpatialProcessor.h"
#include "pipewire_audio.h"
#include <dlfcn.h>
#include <cmath>
#include <cstdio>
#include <cstdlib>
#include <vector>
static void check(bool value, const char *what) { if (!value) { std::fprintf(stderr, "%s\n", what); std::exit(1); } }
int main(int argc,char** argv) {
    check(argc==2,"module path required");
    void* module=dlopen(argv[1],RTLD_NOW|RTLD_LOCAL);
    if(!module) {std::fprintf(stderr,"%s\n",dlerror());return 1;}
    using Entry=bool(*)(const void*,const char*,void*,void*);
    const auto entry=reinterpret_cast<Entry>(dlsym(module,"pengvin_mod_v2"));
    check(entry && !entry(nullptr,nullptr,nullptr,nullptr),"loadable v2 entry rejects null tables");
    check(!dlsym(module,"pengvin_plugin_init"),"retired custom loader entry removed");
    dlclose(module);
    using namespace spotify_radio;
    check(spatialGain({}, {36,0,0}, {}, {1,0,0}, false, true).left == 0, "range cutoff");
    check(spatialGain({}, {}, {}, {}, true, false).left == 0, "receiver off");
    {
        radio::AudioConfig config;
        SpatialProcessor dsp(config.spatial,48000);
        std::vector<short> in(960);
        std::vector<float> out(960);
        for (unsigned i=0;i<480;++i) in[i*2]=in[i*2+1]=short(16384*std::sin(i*6.28318530718/48));
        auto rms=[&] { double energy=0; for (auto sample:out) energy+=std::pow(sample,2); return std::sqrt(energy/out.size()); };
        for (int n=0;n<200;++n) dsp.render(in.data(),out.data(),480,{1,1},1);
        check(std::abs(rms()-.015)<.0003,"full-level music normalizes to native station programme level");
        dsp.setRadioVolume(.25f);
        for (int n=0;n<200;++n) dsp.render(in.data(),out.data(),480,{1,1},1);
        check(std::abs(rms()-.00375)<.0001,"station normalization precedes the shared slider");
    }
    {
        sr_state s{};
        s.timestamp_ns = 1000;
        s.flags = SR_VALID | SR_SELECTED | SR_POWERED | SR_TABLE_RADIO;
        s.source = {0,3,4};
        s.camera_right = {1,0,0};
        s.radio_volume = 1;
        s.receiver_volume = .6f;
        const auto table = radio::mixState(s,s.timestamp_ns);
        check(table.tableDistance == 5 && table.gain.left > 0, "table uses listener distance");
        s.flags |= SR_HEADPHONES;
        check(radio::mixState(s,s.timestamp_ns).tableDistance < 0, "headphones bypass room");

        struct Energy { double direct{}, room{}, late{}, stereo{}, end{}; };
        auto impulse = [](float metres, float level = 1.f) {
            radio::AudioConfig config;
            config.spatial.targetRms = 0;
            SpatialProcessor dsp(config.spatial,48000);
            short in[960]{};
            float out[960]{};
            auto block = [&]{ dsp.render(in,out,480,{.5f * level,.5f * level},0,metres); };
            for (int n=0; n<200; ++n) block();
            Energy e;
            in[0] = in[1] = 16000;
            for (int n=0; n<90; ++n) {
                block();
                in[0] = in[1] = 0;
                for (int i=0; i<960; i+=2) {
                    const double l=out[i], r=out[i+1], power=l*l+r*r;
                    (n == 0 ? e.direct : e.room) += power;
                    if (n >= 10) e.late += power;
                    if (n >= 80) e.end += power;
                    e.stereo += (l-r)*(l-r);
                }
            }
            return e;
        };
        const auto plain = impulse(-1), near = impulse(1), far = impulse(5);
        const double relativePower = (near.direct + near.room) / (plain.direct + plain.room);
        check(relativePower > .60 && relativePower < .90, "nearby table retains exterior level after speaker EQ");
        for (float level : {.3f, .6f}) {
            const auto quieter = impulse(1,level);
            check(std::abs(std::sqrt(quieter.direct / near.direct) - level) < .001 &&
                  std::abs(std::sqrt(quieter.room / near.room) - level) < .001,
                  "receiver scales direct and reflected sound together");
        }
        check(near.room > .15 * near.direct && near.stereo > .05 * near.direct, "audible stereo reflections");
        check(far.room * near.direct > 2 * near.room * far.direct, "room fraction rises with distance");
        check(near.late > .001 * near.direct && near.end < 1e-8 * near.direct, "short decaying room tail");
    }
    for (float rate : {44100.f, 48000.f, 96000.f}) {
        SpatialParameters settings; settings.interior = 1; settings.targetRms = 0;
        SpatialProcessor dsp(settings, rate);
        unsigned frames = unsigned(rate / 100);
        std::vector<short> in(frames * 2, 32767);
        std::vector<float> out(frames * 2);
        for (int block = 0; block < 100; ++block) {
            dsp.render(in.data(), out.data(), frames, {1,1}, 1);
            for (auto v : out) check(std::abs(v) <= .98f, "bounded peak");
        }
        check(out.back() > .89f, "audible settled interior");
        for (int block = 0; block < 200; ++block) dsp.render(in.data(), out.data(), frames, {}, 1);
        check(!dsp.render(in.data(), out.data(), frames, {}, 1), "settles to silence");
    }
}
