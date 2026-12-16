#ifndef THUFUR_SVGA3D_SM5_H
#define THUFUR_SVGA3D_SM5_H
#include <stddef.h>
#include <stdint.h>
#include <stdbool.h>
#include "thufur/shader-info.h"
#include "thufur/svga3d/geometry.h"

static inline bool thufur_storage_writable(uint32_t index)
{
    return index >= THUFUR_DX_RESOURCES && index < THUFUR_STORAGE_CONSTANT_BASE;
}

/* buffer shares the stream API's authoritative storage; counter borrows a
 * create_counter handle. Extents are bytes; elements counts structures. */
typedef struct ThufurSM5Memory {
    void *buffer;
    uint32_t offset, bytes, elements;
    void *counter;
    uint32_t stride, kind, format;
} ThufurSM5Memory;

typedef struct ThufurSM5Sampler {
    uint32_t u, v, w, mip, min, mag;
    float lod_bias, min_lod, max_lod;
    uint32_t anisotropy, compare;
    float border[4];
    /* 0 averages; 1 and 2 take the minimum and maximum. */
    uint32_t reduction;
    /* 1: D3D12's non-normalized coordinates, which 1D and 2D sampling scale
     * by the texture's size. */
    uint32_t flags;
} ThufurSM5Sampler;

typedef struct ThufurSM5Dispatch {
    void *shader;
    uint32_t groups[3], memory_count;
    const ThufurSM5Memory *memory;
    const float *constants;
    uint32_t constant_count;
    uint32_t resource_count;
    const ThufurDXResourceView *resources;
    const ThufurSM5Sampler *samplers;
    ThufurShaderClasses classes;
    void *arguments;
    uint32_t argument_offset;
    /* A D3D12 dispatch's root block, a `ThufurRootBlock`. */
    const void *root;
    /* An ExecuteIndirect count: the indirect dispatch runs only while
     * `count_index` is under the word at `count_offset` in `count`. */
    void *count;
    uint32_t count_offset, count_index;
} ThufurSM5Dispatch;

typedef struct ThufurTessellationBindings {
    void *shader;
    const float *constants;
    uint32_t constant_count;
    const ThufurSM5Memory *memory;
    uint32_t memory_count;
    const ThufurDXResourceView *resources;
    uint32_t resource_count;
    const ThufurSM5Sampler *samplers;
    ThufurShaderClasses classes;
} ThufurTessellationBindings;

typedef struct ThufurSM5GraphicsPlan {
    uint32_t count;
    ThufurStorageBinding bindings[THUFUR_STORAGE_BINDINGS];
} ThufurSM5GraphicsPlan;

typedef struct ThufurIndirectDrawInput {
    void *arguments, *indices;
    uint32_t argument_offset, index_offset, index_width, topology, indexed;
} ThufurIndirectDrawInput;
typedef struct ThufurIndirectDrawPlan {
    void *handle;
    uint32_t vertices, topology;
} ThufurIndirectDrawPlan;

typedef struct ThufurSVGA3DSM5 {
    uint32_t size;
    /* Return 1 while the existing graphics worker compiles. Retrying lends
     * the same bytecode; success returns one owned shader reference. A null
     * notification compiles synchronously during restore. */
    int (*shader)(void *, uint32_t stage, const uint8_t *, size_t,
                  void (*notify)(void *), void *user, void **handle);
    void (*release_shader)(void *);
    int (*dispatch)(void *, const ThufurSM5Dispatch *);
    int (*create_counter)(void *, uint32_t value, void **handle);
    void (*release_counter)(void *handle);
    int (*reset_counter)(void *, void *handle, uint32_t value);
    int (*read_counter)(void *, void *handle, uint32_t *value);
    int (*copy_counter)(void *, void *handle, void *buffer, uint32_t offset);
    int (*device_fences)(void *);
    int (*graphics_plan)(void *, uint32_t stage, uint32_t shader,
                         ThufurSM5GraphicsPlan *);
    int (*graphics_bindings)(void *, uint32_t stage, uint32_t shader,
                             const ThufurSM5Memory *, uint32_t count,
                             void **handle);
    void (*release_graphics)(void *handle);
    int (*image_bindings)(void *, uint32_t stage, uint32_t shader,
                          const ThufurDXResourceView *, uint32_t count,
                          const ThufurSM5Sampler *, void **handle);
    int (*tessellation_bindings)(void *, const ThufurTessellationBindings *,
                                 void **);
    int (*indirect_draw)(void *, const ThufurIndirectDrawInput *,
                         ThufurIndirectDrawPlan *);
} ThufurSVGA3DSM5;
#endif
