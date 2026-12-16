#ifndef THUFUR_SVGA3D_BLEND_H
#define THUFUR_SVGA3D_BLEND_H
#include <stdint.h>

enum {
    THUFUR_BLEND_ENABLE,
    THUFUR_BLEND_SRC,
    THUFUR_BLEND_DST,
    THUFUR_BLEND_EQUATION,
    THUFUR_BLEND_COLOR,
    THUFUR_BLEND_SEPARATE,
    THUFUR_BLEND_SRC_ALPHA,
    THUFUR_BLEND_DST_ALPHA,
    THUFUR_BLEND_EQUATION_ALPHA,
    THUFUR_BLEND_WRITE_MASK,
    /* One past D3D's logic operation, or zero without one. */
    THUFUR_BLEND_LOGIC,
    THUFUR_BLEND_COUNT
};

/* SVGA factor/equation enums; COLOR is ARGB, WRITE_MASK bits are RGBA. */
static inline int thufur_blend_dual_source(const uint32_t *state)
{
    if (!state[THUFUR_BLEND_ENABLE]) {
        return 0;
    }
    const unsigned factors[] = {THUFUR_BLEND_SRC, THUFUR_BLEND_DST,
                                THUFUR_BLEND_SRC_ALPHA, THUFUR_BLEND_DST_ALPHA};
    for (unsigned i = 0; i < (state[THUFUR_BLEND_SEPARATE] ? 4u : 2u); i++) {
        uint32_t factor = state[factors[i]];
        if (factor >= 14 && factor <= 17) {
            return 1;
        }
    }
    return 0;
}
#endif
