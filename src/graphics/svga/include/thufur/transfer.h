#ifndef THUFUR_TRANSFER_H
#define THUFUR_TRANSFER_H
#include <stdint.h>
#include <stddef.h>

#define THUFUR_TRANSFER_RECTS 64

typedef struct ThufurTransferRect {
    uint64_t surface_offset, peer_offset;
    uint32_t row_bytes, rows;
    uint32_t depth;
} ThufurTransferRect;

typedef struct ThufurTransferPlan {
    uint64_t total;
    uint32_t surface_stride, peer_stride;
    uint64_t surface_slice, peer_slice;
    ThufurTransferRect rects[THUFUR_TRANSFER_RECTS];
} ThufurTransferPlan;
/* Validates a packed list of native raw regions, including volume slices,
 * before any transfer: NULL, or why the initialized plan is refused. The byte
 * count is bounded by the shared per-operation transient cap. */
const char *thufur_image_transfer_regions(const ThufurTransferPlan *,
                                          uint32_t count, uint32_t width,
                                          uint32_t height, uint32_t depth,
                                          uint32_t unit, size_t bytes);

#endif
