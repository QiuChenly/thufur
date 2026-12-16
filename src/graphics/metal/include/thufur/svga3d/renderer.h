#ifndef THUFUR_SVGA3D_RENDERER_H
#define THUFUR_SVGA3D_RENDERER_H
#include <stddef.h>
#include <stdint.h>
#include "thufur/svga3d/blend.h"
#include "thufur/svga3d/depth-stencil.h"
#include "thufur/svga3d/raster.h"
#include "thufur/svga3d/samplers.h"

#define THUFUR_ATTRIBUTES 32

enum {
    THUFUR_ALPHA_TEST_ENABLE,
    THUFUR_ALPHA_TEST_FUNC,
    THUFUR_ALPHA_TEST_REF,
    THUFUR_ALPHA_TEST_COUNT
};

/*
 * One draw: its programs, vertices, targets and every state it runs under.
 * The record carries no guest addresses; its pointers are borrowed for the
 * call. IDs are bounded by backend capacity.
 */
typedef struct ThufurDraw {
    /* The color target and the image of it drawn to; UINT32_MAX for none.
     * With raster.colors it agrees with view zero. */
    uint32_t target, target_face, target_level;
    uint32_t vertex_shader, pixel_shader;
    const float *vertex_constants, *pixel_constants;
    uint32_t vertex_constant_count, pixel_constant_count; /* float4 registers */
    /*
     * A triangle list of vertex_count vertices, as packed vertex-major float4
     * data with attribute_count attributes to a vertex. Each unique slot is
     * SVGA3D_DECLUSAGE * 16 + usageIndex (usage < 14, index < 16), with
     * TEXCOORD0..31 for DX and generated vertex/instance IDs at 224/225.
     * Absent shader inputs supply (0,0,0,1). A geometry draw that fetches
     * its vertices lends no attributes.
     */
    uint32_t vertex_count, attribute_count;
    const float *attributes;
    uint32_t slots[THUFUR_ATTRIBUTES];
    ThufurRasterState raster;
    uint32_t textures[THUFUR_SAMPLERS]; /* UINT32_MAX means unbound. */
    ThufurSamplerState samplers[THUFUR_SAMPLERS];
    uint32_t alpha_test[THUFUR_ALPHA_TEST_COUNT];
    /* All fields must be valid, including when blending is disabled. */
    uint32_t blend[THUFUR_BLEND_COUNT];
    /* RGB dithering quantizes normalized targets after blending; float
     * targets and alpha are unchanged. Metal uses ordered 4x4 quantization.
     * The pattern is implementation-dependent, so comparisons allow one RGB
     * quantization step. */
    uint32_t dither;
    /* UINT32_MAX means no depth/stencil attachment; raster selects its image.
     */
    uint32_t depth_attachment;
    ThufurDepthStencilState depth_stencil;
} ThufurDraw;

/*
 * Host-only rendering on the resource module's context.
 * Pixel buffers: tightly packed, top-down BGRX, X reads as 255.
 * Explicit format-extension surfaces follow svga3d/formats.h instead.
 * Invalid input returns -1; budget -2; allocation -3; renderer -4.
 * Draw and upload renderer failures may leave target content unspecified.
 */
typedef struct ThufurSVGA3DRenderer {
    uint32_t size;
    int (*upload)(void *, uint32_t sid, const void *bgrx, size_t bytes);
    int (*readback)(void *, uint32_t sid, void *bgrx, size_t bytes);
    int (*draw)(void *, const ThufurDraw *);
} ThufurSVGA3DRenderer;
#endif
