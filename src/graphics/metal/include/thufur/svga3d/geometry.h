#ifndef THUFUR_SVGA3D_GEOMETRY_H
#define THUFUR_SVGA3D_GEOMETRY_H
#include "thufur/svga3d/renderer.h"
#include "thufur/stream.h"
#include "thufur/shader.h"
#include "thufur/svga3d/pipeline.h"

typedef struct ThufurDXResourceView {
    /* Flags: 1: sRGB, 2: normalized, 4: centered multisample pattern. */
    uint32_t texture, format, elements, flags;
    ThufurTextureView range;
    uint32_t dimension; /* Native DX view dimension for indexed SRVs. */
} ThufurDXResourceView;

#include "thufur/svga3d/spaces.h"

typedef struct ThufurVertexFetch {
    void *index_buffer;
    uint32_t count, instances, first, index_offset, index_width, index_base;
    int32_t base_vertex;
    uint32_t base_instance, instance_offset, primitive_offset;
    bool native_restart; /* Native primitive restart matches D3D cuts,
                            including any primitive IDs the PS reads. */
    bool cut;            /* An all-ones index cuts a strip; D3D12 can turn
                            this off, which Metal's restart cannot. */
    uint32_t rates[THUFUR_ATTRIBUTES], offsets[THUFUR_ATTRIBUTES];
    void *indirect;
    uint32_t topology;
} ThufurVertexFetch;

typedef struct ThufurGeometryDraw {
    ThufurDraw draw;
    uint32_t shader, topology;
    float constants[256][4];
    void *stream;
    void *stream_buffers[4];
    ThufurStreamTargets stream_targets;
    ThufurStreamPlan stream_plan;
    uint32_t capture, rasterize;
    void *auto_buffer, *vertex_buffers[THUFUR_ATTRIBUTES];
    uint32_t vertex_formats[THUFUR_ATTRIBUTES],
        vertex_offsets[THUFUR_ATTRIBUTES], vertex_strides[THUFUR_ATTRIBUTES];
    uint32_t vertex_lengths[THUFUR_ATTRIBUTES];
    uint32_t auto_offset, auto_stride;
    const ThufurVertexFetch *fetch;
    uint32_t vertex_rates[THUFUR_ATTRIBUTES];
    void *bindings[3]; /* Immutable stage bindings, retained by the adapter. */
    void *tessellation[2]; /* Immutable HS/DS bindings, retained by Rust. */
    void *storage[3];      /* Derived SM5 memory bindings, retained by Rust. */
    ThufurShaderClasses
        classes[3]; /* Borrowed through synchronous admission. */
    uint32_t raster_stream;
    ThufurStreamPlan additional_streams[3];
    const ThufurPipelineLease *pipeline;
    /* A D3D12 draw's root block, for shaders that bind through one. */
    const ThufurRootBlock *root;
} ThufurGeometryDraw;
typedef struct ThufurSVGAGeometry {
    uint32_t size;
    int (*draw)(void *, const ThufurGeometryDraw *);
    void *(*bindings)(void *, uint32_t stage, uint32_t shader,
                      const ThufurDXResourceView *, uint32_t count,
                      const ThufurSamplerState *);
    void (*release_bindings)(void *);
} ThufurSVGAGeometry;
/* Uses the shared async-operations poll/discard lifecycle. A deferred draw owns
 * its CPU inputs; resource handles stay adapter-owned until poll completes. */
typedef struct ThufurSVGA3DAsyncGeometry {
    uint32_t size;
    int (*draw)(void *, const ThufurGeometryDraw *, void (*notify)(void *),
                void *);
} ThufurSVGA3DAsyncGeometry;
#endif
