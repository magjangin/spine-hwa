#include "spine_bridge_internal.hpp"

#include <cmath>
#include <algorithm>

using namespace spine;

static inline uint32_t pack_color(float r, float g, float b, float a, bool pma) {
    if (pma) { r *= a; g *= a; b *= a; }
    uint32_t ir = (uint32_t)(std::max(0.0f, std::min(1.0f, r)) * 255.0f);
    uint32_t ig = (uint32_t)(std::max(0.0f, std::min(1.0f, g)) * 255.0f);
    uint32_t ib = (uint32_t)(std::max(0.0f, std::min(1.0f, b)) * 255.0f);
    uint32_t ia = (uint32_t)(std::max(0.0f, std::min(1.0f, a)) * 255.0f);
    return (ia << 24) | (ib << 16) | (ig << 8) | ir;
}

extern "C" {

bool spine_compute_max_bounds(SpineHandle handle, const char* anim_name, float precision,
                             float* out_x, float* out_y, float* out_w, float* out_h) {
    if (!handle || !anim_name) return false;
    SpineInstance* inst = (SpineInstance*)handle;
    Animation* anim = inst->skeletonData->findAnimation(String(anim_name));
    if (!anim) return false;

    if (!(precision > 0.0f) || !std::isfinite(precision)) precision = 0.016f;

    inst->skeleton->setX(0.0f);
    inst->skeleton->setY(0.0f);
    inst->animState->setAnimation(0, anim, false);
    spine_update(handle, 0.0f);

    float duration = anim->getDuration();
    if (!std::isfinite(duration) || duration < 0.0f) duration = 0.0f;
    float min_x = 1e9f, min_y = 1e9f, max_x = -1e9f, max_y = -1e9f;
    bool has_bounds = false;

    for (float t = 0.0f; t <= duration + (precision * 0.5f); t += precision) {
        const SpineRenderData* rd = spine_generate_mesh(handle, false);
        if (rd && rd->vertex_count > 0) {
            float vx0 = 1e9f, vy0 = 1e9f, vx1 = -1e9f, vy1 = -1e9f;
            bool any_finite = false;
            for (uint32_t i = 0; i < rd->vertex_count; ++i) {
                float vx = rd->vertices[i].x;
                float vy = rd->vertices[i].y;
                if (!std::isfinite(vx) || !std::isfinite(vy)) continue;
                vx0 = std::min(vx0, vx);
                vy0 = std::min(vy0, vy);
                vx1 = std::max(vx1, vx);
                vy1 = std::max(vy1, vy);
                any_finite = true;
            }
            float cur_w = any_finite ? (vx1 - vx0) : 0.0f;
            float cur_h = any_finite ? (vy1 - vy0) : 0.0f;
            if (cur_w > 0.0f && cur_h > 0.0f) {
                min_x = has_bounds ? std::min(min_x, vx0) : vx0;
                min_y = has_bounds ? std::min(min_y, vy0) : vy0;
                max_x = has_bounds ? std::max(max_x, vx1) : vx1;
                max_y = has_bounds ? std::max(max_y, vy1) : vy1;
                has_bounds = true;
            }
        }
        spine_update(handle, precision);
    }

    if (!has_bounds) { min_x = 0; min_y = 0; max_x = 100; max_y = 100; }
    if (out_x) *out_x = min_x;
    if (out_y) *out_y = min_y;
    if (out_w) *out_w = std::max(1.0f, max_x - min_x);
    if (out_h) *out_h = std::max(1.0f, max_y - min_y);
    return true;
}

const SpineRenderData* spine_generate_mesh(SpineHandle handle, bool pma) {
    if (!handle) return nullptr;
    SpineInstance* inst = (SpineInstance*)handle;

    inst->vertices.clear();
    inst->indices.clear();
    inst->batches.clear();

    Color& skeletonColor = inst->skeleton->getColor();
    if (skeletonColor.a == 0.0f) {
        inst->renderData.vertex_count = 0;
        inst->renderData.index_count = 0;
        inst->renderData.batch_count = 0;
        return &inst->renderData;
    }

    int current_texture_index = -1;
    int current_blend_mode = -1;
    uint32_t batch_start_index = 0;

    auto flush_batch = [&]() {
        uint32_t count = (uint32_t)inst->indices.size() - batch_start_index;
        if (count > 0 && current_texture_index >= 0) {
            inst->batches.push_back({current_texture_index, current_blend_mode, batch_start_index, count});
            batch_start_index = (uint32_t)inst->indices.size();
        }
    };

    Vector<Slot*>& drawOrder = inst->skeleton->getDrawOrder();

    for (size_t i = 0; i < drawOrder.size(); ++i) {
        Slot* slot = drawOrder[i];
        if (!slot) continue;

        Attachment* attachment = slot->getAttachment();
        if (!attachment || slot->getColor().a == 0.0f) {
            inst->clipper.clipEnd(*slot);
            continue;
        }

        int blend_mode = (int)slot->getData().getBlendMode();

        if (attachment->getRTTI().isExactly(ClippingAttachment::rtti)) {
            inst->clipper.clipStart(*slot, (ClippingAttachment*)attachment);
            continue;
        }

        int texture_index = -1;
        float* worldVertices = nullptr;
        size_t worldVerticesCount = 0;
        float* uvs = nullptr;
        unsigned short* triangles = nullptr;
        size_t trianglesCount = 0;
        Color attachmentColor(1, 1, 1, 1);

        if (attachment->getRTTI().isExactly(RegionAttachment::rtti)) {
            RegionAttachment* region = (RegionAttachment*)attachment;
            attachmentColor = region->getColor();
            if (attachmentColor.a == 0.0f) {
                inst->clipper.clipEnd(*slot);
                continue;
            }

            inst->worldVerticesTemp.setSize(8, 0);
            region->computeWorldVertices(slot->getBone(), inst->worldVerticesTemp, 0, 2);
            worldVertices = inst->worldVerticesTemp.buffer();
            worldVerticesCount = 8;
            uvs = region->getUVs().buffer();

            static unsigned short quadTriangles[6] = { 0, 1, 2, 2, 3, 0 };
            triangles = quadTriangles;
            trianglesCount = 6;

            AtlasRegion* aReg = (AtlasRegion*)region->getRendererObject();
            if (aReg && aReg->page) {
                texture_index = (int)(uintptr_t)aReg->page->getRendererObject() - 1;
            }
        } else if (attachment->getRTTI().isExactly(MeshAttachment::rtti)) {
            MeshAttachment* mesh = (MeshAttachment*)attachment;
            attachmentColor = mesh->getColor();
            if (attachmentColor.a == 0.0f) {
                inst->clipper.clipEnd(*slot);
                continue;
            }

            size_t numVerts = mesh->getWorldVerticesLength();
            inst->worldVerticesTemp.setSize(numVerts, 0);
            mesh->computeWorldVertices(*slot, 0, numVerts, inst->worldVerticesTemp.buffer(), 0, 2);

            worldVertices = inst->worldVerticesTemp.buffer();
            worldVerticesCount = numVerts;
            uvs = mesh->getUVs().buffer();
            triangles = mesh->getTriangles().buffer();
            trianglesCount = mesh->getTriangles().size();

            AtlasRegion* aReg = (AtlasRegion*)mesh->getRendererObject();
            if (aReg && aReg->page) {
                texture_index = (int)(uintptr_t)aReg->page->getRendererObject() - 1;
            }
        } else {
            inst->clipper.clipEnd(*slot);
            continue;
        }

        if (texture_index < 0 || !worldVertices || trianglesCount == 0) {
            inst->clipper.clipEnd(*slot);
            continue;
        }

        if (texture_index != current_texture_index || blend_mode != current_blend_mode) {
            flush_batch();
            current_texture_index = texture_index;
            current_blend_mode = blend_mode;
        }

        Color& slotColor = slot->getColor();
        float r = skeletonColor.r * slotColor.r * attachmentColor.r;
        float g = skeletonColor.g * slotColor.g * attachmentColor.g;
        float b = skeletonColor.b * slotColor.b * attachmentColor.b;
        float a = skeletonColor.a * slotColor.a * attachmentColor.a;
        uint32_t finalColor = pack_color(r, g, b, a, pma);

        if (inst->clipper.isClipping()) {
            inst->clipper.clipTriangles(worldVertices, triangles, trianglesCount, uvs, 2);
            float* clippedVerts = inst->clipper.getClippedVertices().buffer();
            size_t clippedVertsCount = inst->clipper.getClippedVertices().size();
            float* clippedUVs = inst->clipper.getClippedUVs().buffer();
            unsigned short* clippedTris = inst->clipper.getClippedTriangles().buffer();
            size_t clippedTrisCount = inst->clipper.getClippedTriangles().size();

            uint32_t baseVertex = (uint32_t)inst->vertices.size();
            size_t numPoints = clippedVertsCount / 2;
            for (size_t p = 0; p < numPoints; ++p) {
                inst->vertices.push_back({clippedVerts[p * 2], clippedVerts[p * 2 + 1], clippedUVs[p * 2], clippedUVs[p * 2 + 1], finalColor});
            }
            for (size_t t = 0; t < clippedTrisCount; ++t) {
                inst->indices.push_back(baseVertex + clippedTris[t]);
            }
        } else {
            uint32_t baseVertex = (uint32_t)inst->vertices.size();
            size_t numPoints = worldVerticesCount / 2;
            for (size_t p = 0; p < numPoints; ++p) {
                inst->vertices.push_back({worldVertices[p * 2], worldVertices[p * 2 + 1], uvs[p * 2], uvs[p * 2 + 1], finalColor});
            }
            for (size_t t = 0; t < trianglesCount; ++t) {
                inst->indices.push_back(baseVertex + triangles[t]);
            }
        }

        inst->clipper.clipEnd(*slot);
    }

    inst->clipper.clipEnd();
    flush_batch();

    inst->renderData.vertices = inst->vertices.data();
    inst->renderData.vertex_count = (uint32_t)inst->vertices.size();
    inst->renderData.indices = inst->indices.data();
    inst->renderData.index_count = (uint32_t)inst->indices.size();
    inst->renderData.batches = inst->batches.data();
    inst->renderData.batch_count = (uint32_t)inst->batches.size();

    return &inst->renderData;
}

} // extern "C"
