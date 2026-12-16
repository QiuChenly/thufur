#ifndef THUFUR_SVGA3D_MIPMAPS_H
#define THUFUR_SVGA3D_MIPMAPS_H
#include <stddef.h>
#include <stdint.h>
#include "thufur/transfer.h"
#include "thufur/svga3d/samplers.h"

/* Resident color levels, with top-down readback. Generation selects point=1
 * or linear=2; ordered reads complete prior submitted work. */
typedef struct ThufurSVGA3DMipmaps {
    uint32_t size;
    int (*generate)(void *, uint32_t sid, uint32_t filter);
    int (*read)(void *, uint32_t sid, uint32_t face, uint32_t level, void *,
                size_t bytes);
    /* Concatenated native 32-bit color rows, in validated rectangle order. */
    int (*read_regions)(void *, uint32_t sid, uint32_t face, uint32_t level,
                        const ThufurTransferPlan *, uint32_t count, void *,
                        size_t bytes);
    /* Explicit DX generation writes only descendants inside this typed view. */
    int (*generate_view)(void *, uint32_t sid, uint32_t format,
                         ThufurTextureView);
} ThufurSVGA3DMipmaps;
#endif
