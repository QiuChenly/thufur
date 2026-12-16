#ifndef THUFUR_SVGA3D_FORMATS_H
#define THUFUR_SVGA3D_FORMATS_H
#include <stdint.h>

/*
 * An extension of the resource API, using the same context and IDs.
 * Formats: 1 = X8R8G8B8, 2 = A8R8G8B8, 7 = D32, 8 = D16, 10 = D15S1; one 2D
 * face and mip only. D32/D16 use depth/stencil clear/draw without stencil.
 * Existing renderer upload/readback use top-down BGRA for A8 surfaces;
 * clear takes ARGB, and draws retain shader alpha. X8 behavior is unchanged.
 * Replacement and budgets follow the original surface_define contract.
 */
typedef struct ThufurSVGA3DFormats {
    uint32_t size;
    int (*define)(void *, uint32_t sid, uint32_t width, uint32_t height,
                  uint32_t format);
} ThufurSVGA3DFormats;
#endif
