#ifndef THUFUR_METAL_DX_BINDINGS_H
#define THUFUR_METAL_DX_BINDINGS_H
#include "internal.h"

typedef struct DXResourceParams {
    uint32_t flags, elements, shadow, reserved;
} DXResourceParams;
typedef struct DXSamplerParams {
    uint32_t state[4];
    float bias;
    uint32_t addressW, shadow;
    float minLod, maxLod;
    /* Whether a depth format may compare through this sampler in hardware. */
    uint32_t anisotropy, hardware, reserved;
} DXSamplerParams;
_Static_assert(sizeof(DXResourceParams) == 16, "MSL resource layout");
_Static_assert(sizeof(DXSamplerParams) == 48, "MSL sampler layout");

unsigned dx_indexed_handles(MetalShader *);
int dx_encode_indexed(MetalContext *, MetalDXBindings *,
                      NSArray<MetalSurface *> *, MTLResourceID *,
                      DXResourceParams *,
                      NSMutableOrderedSet<id<MTLResource>> *);
#endif
