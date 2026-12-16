#ifndef THUFUR_SVGA3D_COPY_H
#define THUFUR_SVGA3D_COPY_H
#include <stdint.h>
#include "thufur/transfer.h"
/* Copy-node operations address the shared segment directly. begin/seal on the
 * completion interface cover their GPU work, independently of an open render
 * submission. Ranges are nonempty and four-byte aligned; copies cannot overlap.
 * A fill spans at most UINT32_MAX words.
 * Returns 0 when accepted, 1 for bounded backpressure, or a negative error.
 * A deferred operation has no side effects and may be retried after progress.
 */
typedef struct ThufurSVGA3DCopy {
    uint32_t size;
    int (*copy)(void *, void *node, void *segment, uint64_t source,
                uint64_t destination, uint64_t bytes);
    int (*fill)(void *, void *node, void *segment, uint64_t offset,
                uint64_t bytes, uint32_t pattern);
    /* Observe GPU operations in the open packet before a CPU paging step.
     * This is not a submission fence; only completion.seal/poll retires DMA. */
    int (*poll)(void *, void *node);
    /* Completed-source readback uses this node's fixed workspace and queue.
     * The device owns source dependencies and copies bytes to guest mappings.
     */
    void *(*read_buffer)(void *, void *node, size_t bytes);
    int (*read_begin)(void *, void *node, uint32_t sid, uint32_t face,
                      uint32_t level, const ThufurTransferPlan *,
                      uint32_t count, void *pixels, size_t bytes);
    /* One read at a time. Poll consumes a completed read; node destruction
     * joins its worker before releasing source handles or backend code. */
    int (*read_poll)(void *, void *node);
    int (*filled)(void *, void *buffer, uint64_t *value);
} ThufurSVGA3DCopy;
#endif
