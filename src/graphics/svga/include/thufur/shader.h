#ifndef THUFUR_SHADER_H
#define THUFUR_SHADER_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#define THUFUR_SHADER_INPUT_BYTES (256 * 1024)
#define THUFUR_SHADER_OPCODES 8192

/* A texture's shape. A surface is one of the first four; views and shader
 * resources take the rest as well. */
enum {
    THUFUR_TEXTURE_2D = 2,
    THUFUR_TEXTURE_CUBE = 3,
    THUFUR_TEXTURE_3D = 4,
    THUFUR_TEXTURE_2D_ARRAY = 5,
    THUFUR_TEXTURE_2D_MS = 9,
    THUFUR_TEXTURE_2D_MS_ARRAY = 10,
    THUFUR_TEXTURE_CUBE_ARRAY = 11
};

/* The layers a surface of `kind` holds: a cube's six faces, an array's
 * `volume` slices, otherwise one. */
static inline uint32_t thufur_texture_layers(uint32_t kind, uint32_t volume)
{
    return kind == THUFUR_TEXTURE_CUBE       ? 6
           : kind == THUFUR_TEXTURE_2D_ARRAY ? volume
                                             : 1;
}

/* Derived compiler metadata: low 16 bits hold semantic slot + 1 (zero absent).
 * High 16 bits select legacy samplers whose depth binding consumes the lane;
 * zero denotes an unconditional read. SM2 includes thirteen fixed outputs. */
typedef struct ThufurShaderInterface {
    uint32_t major, lanes[128];
} ThufurShaderInterface;
bool thufur_shader_link(const ThufurShaderInterface *vertex,
                        const ThufurShaderInterface *pixel,
                        uint32_t comparisons);
bool thufur_shader_link_control_points(const ThufurShaderInterface *producer,
                                       const ThufurShaderInterface *input);

enum {
    THUFUR_DX_RESOURCES = 128,
    THUFUR_DX_SAMPLERS = 16,
    THUFUR_DX_CONSTANT_BUFFERS = 14,
    THUFUR_DX_UAVS = 64,
    THUFUR_DX_RESOURCE_BINDINGS = THUFUR_DX_RESOURCES + THUFUR_DX_UAVS
};
/* Specialize SM1-3 sampling to bound kinds (two bits per unit: 0=2D,
 * 1=cube, 2=volume). UINT32_MAX selects declaration-time defaults. SM2/3
 * admit cube/volume declarations with 2D images; higher dimensions reject.
 * Returns byte count; zero rejects and preserves the disjoint output. */
size_t thufur_shader_samplers(const unsigned char *input, size_t bytes,
                              uint32_t stage, uint32_t sampler_types,
                              unsigned char *output, size_t capacity);

/* A shader owns its admitted structure; recreate it on replacement or sampling
 * specialization. Calls are serialized by the backend. */
typedef struct ThufurShaderStructure ThufurShaderStructure;
ThufurShaderStructure *
thufur_shader_structure_create(const unsigned char *input, size_t bytes,
                               uint32_t stage);
void thufur_shader_structure_destroy(ThufurShaderStructure *structure);
uint32_t thufur_shader_tessellation_phase(const ThufurShaderStructure *,
                                          uint32_t index);
typedef struct ThufurShaderClasses {
    uint32_t count;
    const uint32_t (
        *instances)[2]; /* Function table ID and packed pointer data. */
} ThufurShaderClasses;
#define THUFUR_SHADER_CLASS_INSTANCES 253
bool thufur_shader_structure_linkage(const ThufurShaderStructure *,
                                     const uint32_t (*instances)[2],
                                     uint32_t count);
enum ThufurPixelProfile {
    THUFUR_PIXEL_NO_OUTPUT_COLOR = 4,
    THUFUR_PIXEL_OUTPUT_DEPTH = 8,
    THUFUR_PIXEL_CONDITIONAL_COLOR = 16,
    THUFUR_PIXEL_EARLY_DEPTH_STENCIL = 64,
    THUFUR_PIXEL_COLOR_MASK_SHIFT = 8,
    THUFUR_PIXEL_DISCARD = 1 << 16,
};
/* Metadata for admitted pixel tokens; unknown layouts return zero. */
uint32_t thufur_shader_pixel_profile(const unsigned char *input, size_t bytes);

/* Pack mapped float4 constants; missing registers become zero. Borrow aligned
 * source[mappings], values[count*4] and disjoint output[mappings*4]. Both
 * counts are <=256; values may be NULL for zero count. A mapping's high bit
 * selects literals at the packed index; literals is NULL or mappings float4s.
 * Invalid extents preserve output. */
bool thufur_shader_pack_constants(const uint32_t *source, uint32_t mappings,
                                  const float *values, uint32_t count,
                                  const float *literals, float *output);

#endif
