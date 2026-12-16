#ifndef THUFUR_SVGA3D_ASYNC_OPS_H
#define THUFUR_SVGA3D_ASYNC_OPS_H
#include "thufur/transfer.h"
#include "thufur/svga3d/renderer.h"

/* One ordered host operation per kind. Begin snapshots validated inputs; poll
 * returns 1 while pending, 0 on completion or a negative error. Completed
 * pixels remain valid until the next begin or backend reset/destruction.
 * Workers never access guest memory. notify is a thread-safe wakeup hint;
 * reset/destruction joins it with the host operation. */
typedef struct ThufurSVGA3DAsyncOps {
    uint32_t size;
    int (*read_begin)(void *, uint32_t sid, uint32_t face, uint32_t level,
                      const ThufurTransferPlan *, uint32_t count, size_t bytes,
                      void (*notify)(void *), void *user);
    int (*read_poll)(void *, const void **pixels);
    /* Draw returns 0 after inline completion, 1 when deferred, or an error.
     * Only blocking work is snapshotted. It retains the active batch; no other
     * backend operation may run until poll completes, except a residency
     * eviction callback serviced by poll. notify is a
     * thread-safe wakeup hint; reset/destruction joins it with the worker. */
    int (*draw)(void *, const ThufurDraw *, void (*notify)(void *), void *);
    /* A cold definition snapshots bytecode and returns 1. After poll finishes,
     * replay with the same slot/stage/bytes installs it, or discard releases
     * it. Compilation failure and changed replay inputs retain the prior
     * shader. */
    int (*shader_define)(void *, uint32_t slot, uint32_t stage,
                         const unsigned char *, size_t, void (*notify)(void *),
                         void *);
    int (*poll)(void *);
    void (*discard)(void *);
    /* Draws of the open packet encode behind decoding. Returns 0 when none
     * remain, 1 while some do, and 2 while one blocks on cold work, when
     * decoding yields instead of reaching a backend call that must join. */
    int (*queued)(void *);
    /* Translates a definition a packet that has not started will bind,
     * beside others: 0 once defining it needs no translation (or binding
     * reports its failure), 1 while it translates, or an error. notify is a
     * thread-safe wakeup hint for the end of a translation. */
    int (*shader_prefetch)(void *, uint32_t stage, const unsigned char *,
                           size_t, void (*notify)(void *), void *);
} ThufurSVGA3DAsyncOps;
#endif
