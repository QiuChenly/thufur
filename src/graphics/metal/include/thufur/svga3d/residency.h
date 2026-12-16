#ifndef THUFUR_SVGA3D_RESIDENCY_H
#define THUFUR_SVGA3D_RESIDENCY_H
#include <stdint.h>
#include <stdbool.h>
#include "thufur/transfer.h"

/* Host caches of segment allocations. The frontend registers host-owned CPU
 * bytes before allocation and native images before definition. It touches all
 * resources in one command scope, keeping the scope open across async polls.
 * Eviction runs on the command's frontend thread, including a parked worker's
 * requests. The callback writes back dirty bytes and releases the realization
 * before removing its record. No guest pointer reaches the renderer. */
typedef struct ThufurSVGA3DResidency {
    uint32_t size;
    int (*configure)(void *, int (*evict)(void *, uint32_t), void *user);
    int (*update)(void *, uint32_t sid, uint64_t cpu_bytes);
    int (*remove)(void *, uint32_t sid);
    int (*command)(void *, bool begin);
    void (*touch)(void *, uint32_t sid);
    /* A NULL initial pointer allocates shared storage for direct population. */
    int (*buffer)(void *, uint32_t sid, uint32_t bytes, const void *initial,
                  void **handle, void **data);
    /* Replace CPU-authoritative storage. Until finish, the old bytes still
     * occupy the pool; only the prospective bytes occupy authority. */
    int (*cpu)(void *, uint64_t old_bytes, uint64_t new_bytes);
    void (*cpu_finish)(void *, bool commit);
    void (*pin)(void *, uint32_t sid, bool pinned);
    /* Frontend only, after display_prepare runs. Encodes a GPU pass filling
     * a host surface from the primary with BGRA pixels, opaque unless `alpha`
     * keeps the surface's, ordered before work submitted later, and returns
     * without waiting; `done` runs once on a backend thread when it ends. An
     * `ordered` pass also follows the work submitted before it; otherwise the
     * primary's writer must have retired. */
    int (*scanout_begin)(void *, uint32_t sid, void *surface, bool alpha,
                         bool ordered, void (*done)(void *, bool completed),
                         void *data);
    /* Waits until every pass's `done` has returned. */
    void (*scanout_wait)(void *);
    /* Copies a surface no pass is filling into tight rows. */
    int (*scanout_read)(void *, void *surface, void *pixels, uint64_t bytes);
    /* Completed-source raw readback, independent of the rendering queue. */
    int (*read)(void *, uint32_t sid, uint32_t face, uint32_t level,
                const ThufurTransferPlan *, uint32_t count, void *pixels,
                size_t bytes);
    void *(*read_buffer)(void *, size_t bytes);
    int (*display_prepare)(void *);
} ThufurSVGA3DResidency;
#endif
