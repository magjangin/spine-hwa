#include "spine_bridge_internal.hpp"

#include <climits>
#include <cstring>

using namespace spine;

// Spine 3.8 UTF-8 파일 지원 확장
class Utf8SpineExtension : public DefaultSpineExtension {
public:
    virtual char* _readFile(const String& path, int* length) override {
        *length = 0;
        FILE* file = open_utf8_rb(path.buffer());
        if (!file) return nullptr;
        if (fseek(file, 0, SEEK_END) != 0) {
            fclose(file);
            return nullptr;
        }
        long size = ftell(file);
        if (size <= 0 || size > INT_MAX || fseek(file, 0, SEEK_SET) != 0) {
            fclose(file);
            return nullptr;
        }
        char* data = SpineExtension::alloc<char>((size_t)size, __FILE__, __LINE__);
        if (!data) {
            fclose(file);
            return nullptr;
        }
        size_t read = fread(data, 1, (size_t)size, file);
        fclose(file);
        *length = (int)read;
        return data;
    }
};

namespace spine {
    SpineExtension* getDefaultExtension() {
        return new Utf8SpineExtension();
    }
}

extern "C" {

SpineHandle spine_create(const char* atlas_path, const char* data_path, bool is_json, char* error_buf, int error_buf_len) {
    if (!atlas_path || !data_path) {
        set_error(error_buf, error_buf_len, "경로가 지정되지 않았습니다.");
        return nullptr;
    }

    Bone::setYDown(true);
    SpineInstance* inst = new SpineInstance();

    try {
        inst->atlas = new Atlas(String(atlas_path), &inst->textureLoader);
    } catch (...) {
        set_error(error_buf, error_buf_len, "아틀라스 파일 로드 실패");
        delete inst;
        return nullptr;
    }

    // 파일을 못 읽으면 Atlas 생성자는 예외 없이 페이지 0개로 끝나므로 여기서 걸러낸다.
    if (!inst->atlas || inst->atlas->getPages().size() == 0) {
        set_error(error_buf, error_buf_len, "아틀라스 파일이 비어 있거나 읽을 수 없습니다.");
        delete inst;
        return nullptr;
    }

    // Spine 3.8.99 전용 버전 사전 검증
    {
        FILE* f = open_utf8_rb(data_path);
        if (f) {
            char header[512] = {0};
            size_t n = fread(header, 1, sizeof(header) - 1, f);
            fclose(f);
            char ver[16] = {0};
            bool found = false;

            if (is_json) {
                const char* k = strstr(header, "\"spine\"");
                const char* p = k ? strchr(k + 7, '"') : nullptr;
                if (p) {
                    p++;
                    size_t len = 0;
                    while (*p && *p != '"' && len < 15) ver[len++] = *p++;
                    found = len > 0;
                }
            } else if (n > 10) {
                for (size_t i = 0; i + 4 < n; ++i) {
                    if (header[i] == '3' && header[i+1] == '.' && header[i+2] == '8' && header[i+3] == '.') {
                        size_t len = 0;
                        while (i + len < n && len < 15 && header[i + len] > ' ' && header[i + len] < 127) {
                            ver[len] = header[i + len];
                            len++;
                        }
                        found = true;
                        break;
                    }
                }
            }

            if (found && strncmp(ver, "3.8", 3) != 0) {
                if (error_buf && error_buf_len > 0) {
                    snprintf(error_buf, (size_t)error_buf_len, "스켈레톤 버전(%s)이 3.8.99 런타임과 일치하지 않습니다.", ver);
                }
                delete inst;
                return nullptr;
            }
        }
    }

    AtlasAttachmentLoader loader(inst->atlas);
    try {
        if (is_json) {
            SkeletonJson json(&loader);
            inst->skeletonData = json.readSkeletonDataFile(String(data_path));
            if (!inst->skeletonData) {
                set_error(error_buf, error_buf_len, json.getError().buffer());
                delete inst;
                return nullptr;
            }
        } else {
            SkeletonBinary binary(&loader);
            inst->skeletonData = binary.readSkeletonDataFile(String(data_path));
            if (!inst->skeletonData) {
                set_error(error_buf, error_buf_len, binary.getError().buffer());
                delete inst;
                return nullptr;
            }
        }
    } catch (...) {
        set_error(error_buf, error_buf_len, "스켈레톤 데이터 파싱 오류");
        delete inst;
        return nullptr;
    }

    if (inst->skeletonData->getAnimations().size() == 0) {
        set_error(error_buf, error_buf_len, "스켈레톤에 애니메이션이 없습니다.");
        delete inst;
        return nullptr;
    }

    inst->skeleton = new Skeleton(inst->skeletonData);
    inst->animStateData = new AnimationStateData(inst->skeletonData);
    inst->animState = new AnimationState(inst->animStateData);
    inst->animState->setTimeScale(1.0f);

    Animation* firstAnim = inst->skeletonData->getAnimations()[0];
    inst->animState->setAnimation(0, firstAnim, true);

    inst->skeleton->setToSetupPose();
    inst->skeleton->updateWorldTransform();

    if (inst->skeletonData->getSkins().size() > 0) {
        inst->skeleton->setSkin(inst->skeletonData->getSkins()[0]);
        inst->skeleton->setSlotsToSetupPose();
    }

    return (SpineHandle)inst;
}

void spine_destroy(SpineHandle handle) {
    delete (SpineInstance*)handle;
}

int32_t spine_get_page_count(SpineHandle handle) {
    return handle ? (int32_t)((SpineInstance*)handle)->textureLoader.pages.size() : 0;
}

const char* spine_get_page_path(SpineHandle handle, int32_t page_index) {
    if (!handle) return "";
    auto& pages = ((SpineInstance*)handle)->textureLoader.pages;
    return (page_index >= 0 && page_index < (int32_t)pages.size()) ? pages[page_index].path.c_str() : "";
}

void spine_set_page_texture_size(SpineHandle handle, int32_t page_index, int32_t width, int32_t height) {
    if (!handle) return;
    auto& pages = ((SpineInstance*)handle)->textureLoader.pages;
    if (page_index >= 0 && page_index < (int32_t)pages.size()) {
        pages[page_index].width = width;
        pages[page_index].height = height;
        if (pages[page_index].page) {
            pages[page_index].page->width = width;
            pages[page_index].page->height = height;
        }
    }
}

int32_t spine_get_animation_count(SpineHandle handle) {
    return handle ? (int32_t)((SpineInstance*)handle)->skeletonData->getAnimations().size() : 0;
}

const char* spine_get_animation_name(SpineHandle handle, int32_t index) {
    if (!handle) return "";
    auto& anims = ((SpineInstance*)handle)->skeletonData->getAnimations();
    return (index >= 0 && index < (int32_t)anims.size()) ? anims[index]->getName().buffer() : "";
}

float spine_get_animation_duration_by_index(SpineHandle handle, int32_t index) {
    if (!handle) return 0.0f;
    auto& anims = ((SpineInstance*)handle)->skeletonData->getAnimations();
    return (index >= 0 && index < (int32_t)anims.size()) ? anims[index]->getDuration() : 0.0f;
}

int32_t spine_get_skin_count(SpineHandle handle) {
    return handle ? (int32_t)((SpineInstance*)handle)->skeletonData->getSkins().size() : 0;
}

const char* spine_get_skin_name(SpineHandle handle, int32_t index) {
    if (!handle) return "";
    auto& skins = ((SpineInstance*)handle)->skeletonData->getSkins();
    return (index >= 0 && index < (int32_t)skins.size()) ? skins[index]->getName().buffer() : "";
}

bool spine_set_animation(SpineHandle handle, const char* name, bool loop) {
    if (!handle || !name) return false;
    SpineInstance* inst = (SpineInstance*)handle;
    Animation* anim = inst->skeletonData->findAnimation(String(name));
    if (!anim) return false;
    TrackEntry* current = inst->animState->getCurrent(0);
    if (current && current->getAnimation() == anim) return false;
    inst->animState->setAnimation(0, anim, loop);
    return true;
}

bool spine_set_skin(SpineHandle handle, const char* name) {
    if (!handle || !name) return false;
    SpineInstance* inst = (SpineInstance*)handle;
    Skin* skin = inst->skeletonData->findSkin(String(name));
    if (!skin || inst->skeleton->getSkin() == skin) return false;
    inst->skeleton->setSkin(skin);
    inst->skeleton->setSlotsToSetupPose();
    return true;
}

void spine_set_time(SpineHandle handle, float time) {
    if (!handle) return;
    TrackEntry* track = ((SpineInstance*)handle)->animState->getCurrent(0);
    if (track && track->getTrackTime() != time) track->setTrackTime(time);
}

float spine_get_time(SpineHandle handle) {
    if (!handle) return 0.0f;
    TrackEntry* track = ((SpineInstance*)handle)->animState->getCurrent(0);
    return track ? track->getAnimationTime() : 0.0f;
}

float spine_get_duration(SpineHandle handle) {
    if (!handle) return 0.0f;
    TrackEntry* track = ((SpineInstance*)handle)->animState->getCurrent(0);
    return track ? track->getAnimationEnd() : 0.0f;
}

void spine_set_loop(SpineHandle handle, bool loop) {
    if (!handle) return;
    TrackEntry* track = ((SpineInstance*)handle)->animState->getCurrent(0);
    if (track) track->setLoop(loop);
}

bool spine_get_loop(SpineHandle handle) {
    if (!handle) return false;
    TrackEntry* track = ((SpineInstance*)handle)->animState->getCurrent(0);
    return track ? track->getLoop() : false;
}

void spine_set_timescale(SpineHandle handle, float timescale) {
    if (handle) ((SpineInstance*)handle)->animState->setTimeScale(timescale);
}

float spine_get_timescale(SpineHandle handle) {
    return handle ? ((SpineInstance*)handle)->animState->getTimeScale() : 1.0f;
}

void spine_set_position(SpineHandle handle, float x, float y) {
    if (!handle) return;
    SpineInstance* inst = (SpineInstance*)handle;
    inst->skeleton->setX(x);
    inst->skeleton->setY(y);
}

void spine_get_position(SpineHandle handle, float* out_x, float* out_y) {
    if (!handle) return;
    SpineInstance* inst = (SpineInstance*)handle;
    if (out_x) *out_x = inst->skeleton->getX();
    if (out_y) *out_y = inst->skeleton->getY();
}

void spine_set_scale(SpineHandle handle, float scale_x, float scale_y) {
    if (!handle) return;
    SpineInstance* inst = (SpineInstance*)handle;
    inst->skeleton->setScaleX(scale_x);
    inst->skeleton->setScaleY(scale_y);
}

void spine_update(SpineHandle handle, float dt) {
    if (!handle) return;
    SpineInstance* inst = (SpineInstance*)handle;
    inst->skeleton->update(dt);
    inst->animState->update(dt);
    inst->animState->apply(*inst->skeleton);
    inst->skeleton->updateWorldTransform();
}

void spine_apply_setup_pose(SpineHandle handle) {
    if (!handle) return;
    SpineInstance* inst = (SpineInstance*)handle;
    inst->skeleton->setToSetupPose();
    inst->skeleton->updateWorldTransform();
}

} // extern "C"
