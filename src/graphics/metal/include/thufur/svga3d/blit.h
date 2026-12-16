#ifndef THUFUR_SVGA3D_BLIT_H
#define THUFUR_SVGA3D_BLIT_H
#include <stdint.h>

/* Selected color mip rectangles, no format-space change. Equal-size native
 * equal-format rectangles copy bits directly; other blits sample float color.
 * Point=0, linear=1. Pixel centers are mapped proportionally; linear samples
 * clamp to the source rectangle. Outside destination pixels are preserved.
 * Submission follows the existing batch ordering/completion contract. */
typedef struct ThufurBlitRect {
    uint32_t x, y, width, height;
} ThufurBlitRect;
typedef struct ThufurBlit {
    uint32_t source, target;
    ThufurBlitRect src, dst;
    uint32_t filter;
    uint32_t source_level, target_level, source_face, target_face;
} ThufurBlit;
static inline int thufur_blit_rect_valid(ThufurBlitRect r, uint32_t w,
                                         uint32_t h)
{
    return r.width && r.height && (uint64_t)r.x + r.width <= w &&
           (uint64_t)r.y + r.height <= h;
}
typedef struct ThufurSVGABlit {
    uint32_t size;
    int (*blit)(void *, const ThufurBlit *);
} ThufurSVGABlit;
#endif
