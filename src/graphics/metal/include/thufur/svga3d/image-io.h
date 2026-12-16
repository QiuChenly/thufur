#ifndef THUFUR_SVGA3D_IMAGE_IO_H
#define THUFUR_SVGA3D_IMAGE_IO_H
#include "thufur/transfer.h"

/* Raw guest-format bytes, concatenated in validated rectangle/volume order.
 * All input spans and scratch allocations are validated before any write.
 * Calls retire prior work; pixels are host-owned, never guest mappings. */
typedef struct ThufurSVGA3DImageIO {
    uint32_t size;
    int (*transfer)(void *, uint32_t sid, uint32_t face, uint32_t level,
                    const ThufurTransferPlan *, uint32_t count, void *pixels,
                    size_t bytes, uint32_t upload);
} ThufurSVGA3DImageIO;

/* Reusable packed bytes and image/mip scratch, charged to the working pool.
 * One frontend lease at a time; pixels remain valid until release or reset.
 * Readback into leased pixels needs no additional working storage. No guest
 * pointers enter the renderer. */
typedef struct ThufurSVGA3DImageWorkspace {
    uint32_t size;
    size_t bytes;
    void *(*acquire)(void *);
    void (*release)(void *);
} ThufurSVGA3DImageWorkspace;
#endif
