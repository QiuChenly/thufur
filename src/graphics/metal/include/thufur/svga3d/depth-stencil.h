#ifndef THUFUR_SVGA3D_DEPTH_STENCIL_H
#define THUFUR_SVGA3D_DEPTH_STENCIL_H
#include "thufur/svga3d/mip-storage.h"

/* D24S8, or D32/D16/D15S1 through the formats interface; native DX depth
 * mip/array images use mip storage and the raster/clear image selectors.
 * IDs share the existing color-surface namespace.
 * Compare/operation values use the public SVGA3D enums (1..8).
 * This host interface alone does not advertise a guest capability. */
typedef struct ThufurDepthStencilState {
    uint32_t depth_enable, depth_write, depth_func;
    uint32_t stencil_enable, stencil_func, reference, read_mask, write_mask;
    uint32_t fail, depth_fail, pass;
    uint32_t two_sided, back_func, back_fail, back_depth_fail, back_pass;
    uint32_t depth_bias[2]; /* Float32 bits: slope scale, normalized offset. */
    /* The back face's own reference and masks, which D3D12 sets apart from
     * the front's; every other source sets the front's values here. */
    uint32_t back_reference, back_read_mask, back_write_mask;
} ThufurDepthStencilState;

typedef struct ThufurDepthStencilClear {
    uint32_t color, attachment;    /* Absent attachment IDs are UINT32_MAX. */
    uint32_t flags, argb, stencil; /* flags: color=1, depth=2, stencil=4 */
    float depth;
    uint32_t rectangle_count; /* zero means the entire attachment */
    const ThufurClearRect *rectangles;
    uint32_t color_face, color_level;
    uint32_t color_srgb; /* Encode RGB from the linear ARGB clear value. */
    uint32_t depth_face, depth_level; /* Select the depth/stencil image. */
} ThufurDepthStencilClear;

typedef struct ThufurSVGA3DDepthStencil {
    uint32_t size;
    int (*define)(void *, uint32_t id, uint32_t width, uint32_t height);
    int (*clear)(void *, const ThufurDepthStencilClear *);
} ThufurSVGA3DDepthStencil;
#endif
