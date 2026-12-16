#ifndef THUFUR_SVGA3D_SEGMENT_H
#define THUFUR_SVGA3D_SEGMENT_H
#include <stdint.h>
#include "thufur/svga3d/blit.h"
/* The shared placement heap is allocated only at extension negotiation (or
 * early restore). Its CPU address remains stable until destroy after draining
 * GPU work and removing the guest RAM mapping. Legacy guests allocate none.
 * `buffer` makes a stream buffer whose storage is the segment's bytes at
 * `offset`, for a buffer only the CPU writes; `data` is their CPU address.
 * `store` writes the pixels `part` of an image into the segment's bytes at
 * `offset`, rows `pitch` apart, on the GPU and in command order: the bytes are
 * there once the work encoded so far has completed. The image's rectangle
 * `to` takes the rectangle `from` of a surface's first image, bit for bit
 * when their sizes are equal and by the blit's linear filter otherwise.
 * `load` copies rows of such a stream buffer from `offset`, `pitch` apart in
 * slices `slice` apart, into the box `image` (x, y, z, width, height, depth)
 * of one face and level of a surface, in the same order. The buffer's own
 * storage is the source: the segment's buffer aliases every texture placed
 * in it, and a partial copy between aliasing resources is undefined. It
 * returns 1, having copied nothing, for a surface whose texture holds other
 * bytes than the guest's rows. */
typedef struct ThufurSVGA3DSegment {
    uint32_t size;
    uint64_t (*limit)(void *);
    void *(*create)(void *, uint64_t bytes, void **cpu);
    void (*destroy)(void *, void *);
    int (*buffer)(void *, void *segment, uint64_t offset, uint32_t bytes,
                  uint32_t tracked, void **handle, void **data);
    int (*store)(void *, void *segment, uint32_t sid,
                 const ThufurBlitRect *from, const ThufurBlitRect *to,
                 const ThufurBlitRect *part, uint64_t offset, uint32_t pitch);
    int (*load)(void *, void *buffer, uint32_t offset, uint32_t pitch,
                uint32_t slice, uint32_t sid, uint32_t face, uint32_t level,
                const uint32_t image[6]);
} ThufurSVGA3DSegment;
#endif
