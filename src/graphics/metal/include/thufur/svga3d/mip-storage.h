#ifndef THUFUR_SVGA3D_MIP_STORAGE_H
#define THUFUR_SVGA3D_MIP_STORAGE_H
#include <stddef.h>
#include <stdint.h>
#include "thufur/transfer.h"

/* Fill is synchronous and runs once after validation, before any GPU write.
 * Its output is owned by the backend until the queued upload completes. */
typedef int (*ThufurUploadFill)(void *source, void *pixels, size_t bytes);

typedef struct ThufurClearRect {
    uint32_t x, y, width, height;
} ThufurClearRect;

/* Resident typed mip storage, coherent with renderer uploads and rendering.
 * Invalid requests preserve allocations/content; all levels count toward
 * budget. atomic_views is 0/1, requesting raw R32 UAV atomics on compatible
 * 32-bit color storage without changing its ordinary typed views. */
typedef struct ThufurSVGA3DMipStorage {
    uint32_t size;
    int (*define)(void *, uint32_t sid, uint32_t width, uint32_t height,
                  uint32_t depth, uint32_t kind, uint32_t format,
                  uint32_t levels, uint32_t atomic_views);
    int (*upload)(void *, uint32_t sid, uint32_t face, uint32_t level,
                  const void *, size_t bytes);
    /* Packed top-down rows for X8R8G8B8, A8R8G8B8 and R8G8B8A8 planes.
     * Every region is validated before writes; overlaps retain command order.
     */
    int (*upload_regions)(void *, uint32_t sid, uint32_t face, uint32_t level,
                          const ThufurTransferPlan *, uint32_t count,
                          size_t bytes, ThufurUploadFill, void *source);
    /* One encoded texel fills each rectangle in every selected layer. Zero
     * rectangles fill the whole view; volume slices require that whole-view
     * form. Validate all ranges before changing any subresource. */
    int (*clear)(void *, uint32_t sid, uint32_t level, uint32_t first,
                 uint32_t count, const void *pixel, size_t bytes,
                 const ThufurClearRect *rectangles, uint32_t rectangle_count);
    int (*compressed)(void *, uint32_t format);
} ThufurSVGA3DMipStorage;
#endif
