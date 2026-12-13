#pragma once

#include "spine_bridge.h"

#include <spine/spine.h>
#include <vector>
#include <string>
#include <cstdio>
#include <cstdint>

#ifdef _WIN32
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <windows.h>
#endif

// UTF-8 경로를 바이너리 읽기 모드로 연다 (Windows는 _wfopen으로 한글 경로 지원).
inline FILE* open_utf8_rb(const char* utf8_path) {
    if (!utf8_path) return nullptr;
#ifdef _WIN32
    int wlen = MultiByteToWideChar(CP_UTF8, 0, utf8_path, -1, nullptr, 0);
    if (wlen <= 0) return fopen(utf8_path, "rb");
    std::vector<wchar_t> wpath(wlen);
    MultiByteToWideChar(CP_UTF8, 0, utf8_path, -1, wpath.data(), wlen);
    return _wfopen(wpath.data(), L"rb");
#else
    return fopen(utf8_path, "rb");
#endif
}

inline void set_error(char* buf, int len, const char* msg) {
    if (buf && len > 0) snprintf(buf, (size_t)len, "%s", msg);
}

struct BridgeAtlasPageInfo {
    std::string path;
    int width, height;
    spine::AtlasPage* page;
};

class BridgeTextureLoader : public spine::TextureLoader {
public:
    std::vector<BridgeAtlasPageInfo> pages;

    virtual void load(spine::AtlasPage& page, const spine::String& path) override {
        int page_idx = (int)pages.size();
        pages.push_back({path.buffer(), page.width, page.height, &page});
        page.setRendererObject((void*)(uintptr_t)(page_idx + 1));
    }
    virtual void unload(void*) override {}
};

struct SpineInstance {
    BridgeTextureLoader textureLoader;
    spine::Atlas* atlas = nullptr;
    spine::SkeletonData* skeletonData = nullptr;
    spine::Skeleton* skeleton = nullptr;
    spine::AnimationStateData* animStateData = nullptr;
    spine::AnimationState* animState = nullptr;

    std::vector<SpineVertex> vertices;
    std::vector<uint32_t> indices; // 65535 정점 초과 메시도 안전하도록 32비트
    std::vector<SpineDrawBatch> batches;
    SpineRenderData renderData{};

    spine::Vector<float> worldVerticesTemp;
    spine::SkeletonClipping clipper;

    ~SpineInstance() {
        delete animState;
        delete animStateData;
        delete skeleton;
        delete skeletonData;
        delete atlas;
    }
};
