#ifndef THUFUR_SVGA3D_STATE_H
#define THUFUR_SVGA3D_STATE_H
#include <stddef.h>
#include <stdint.h>

/* Color mip levels use BGRA bytes. Depth/stencil uses the existing exact
 * uint32_t readback layout. Multisample resources retain every sample as
 * described by the optional multisample contract. Calls drain GPU work.
 */
typedef struct ThufurSVGA3DState {
    uint32_t size;
    int (*read)(void *, uint32_t sid, uint32_t level, void *, size_t bytes);
    int (*write)(void *, uint32_t sid, uint32_t level, const void *,
                 size_t bytes);
} ThufurSVGA3DState;
#endif
