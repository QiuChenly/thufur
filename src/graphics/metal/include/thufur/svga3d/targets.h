#ifndef THUFUR_SVGA3D_TARGETS_H
#define THUFUR_SVGA3D_TARGETS_H
#include "thufur/svga3d/blend.h"
#include "thufur/svga3d/depth-stencil.h"
#include "thufur/pixels.h"

/* DX binds eight views; traditional devices use at most four. */
#define THUFUR_COLOR_TARGETS 8

typedef struct ThufurColorTarget {
    uint32_t surface, face, level, write_mask;
    /* Draws only: sRGB encoding and this view's blend equation, using
     * THUFUR_BLEND_* indices (color and write mask are unused). */
    uint32_t srgb, blend[THUFUR_BLEND_COUNT];
    uint32_t view_format; /* Draw interpretation; zero keeps storage. */
    /* Buffer views use face/level for first element/count. This borrowed
     * stream handle is call-owned; it never enters serialized guest state. */
    void *buffer;
    uint32_t layers; /* Draw range starting at face; zero retains one layer. */
} ThufurColorTarget;

typedef struct ThufurTargetClear {
    ThufurDepthStencilClear input;
    ThufurColorTarget colors[THUFUR_COLOR_TARGETS];
} ThufurTargetClear;

/* Up to maximum() single-sample color views share one raster/depth
 * operation. Absent views use UINT32_MAX. Validate the entire group before
 * changing pixels. Draw views are carried by the raster layout; masks, sRGB
 * and blend do not affect CLEAR, which requires view_format zero. Typed DX
 * clears supply their encoded bytes through mip storage. */
typedef struct ThufurSVGATargets {
    uint32_t size;
    uint32_t (*maximum)(void *);
    int (*clear)(void *, const ThufurTargetClear *);
    int (*clear_buffer)(void *, void *, uint32_t first, uint32_t count,
                        const void *pixel, uint32_t unit,
                        const ThufurClearRect *, uint32_t rectangles);
} ThufurSVGATargets;
#endif
