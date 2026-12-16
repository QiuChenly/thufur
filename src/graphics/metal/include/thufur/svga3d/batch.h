#ifndef THUFUR_SVGA3D_BATCH_H
#define THUFUR_SVGA3D_BATCH_H
#include <stdint.h>
/* Host-only interface; it adds no guest capability.
 * Draws remain synchronous until begin succeeds. finish waits for all pending
 * draws while retaining the batch. A caller must finish before publishing a
 * guest fence. Reset/destruction drains and cancels an active batch.
 * At most 128 operations may be pending between automatic completion waits.
 */
typedef struct ThufurSVGA3DBatch {
    uint32_t size;
    int (*begin)(void *);
    int (*finish)(void *);
} ThufurSVGA3DBatch;

/* submit ends an active batch without waiting. poll returns 1 while operations
 * remain in flight, 0 after successful completion, or a negative error that
 * stays latched until recovery or reset.
 * begin/finish wait for earlier batches.
 * The adapter must report pending work through BUSY and finish before
 * publishing fences, or observe successful poll completion. Resource reads/
 * replacements and reset/destruction still synchronize. Backpressure retains
 * the same 128-operation bound across submissions. */
typedef struct ThufurSVGA3DAsyncBatch {
    uint32_t size;
    int (*submit)(void *);
    int (*poll)(void *);
    /* submit for a decode slice that ends inside its packet: draws recorded
     * for an open render pass stay recorded, so the next slice's draws join
     * that pass. Anything else that encodes first closes it, in order. */
    int (*pause)(void *);
} ThufurSVGA3DAsyncBatch;

/* Acknowledgement of a reported GPU failure. recover waits for all
 * in-flight work, ends any batch and clears the latched failure while
 * retaining resources and bindings. It returns 1 after clearing a failure and
 * 0 when none was latched. */
typedef struct ThufurSVGA3DRecovery {
    uint32_t size;
    int (*recover)(void *);
} ThufurSVGA3DRecovery;

/* Engine 0 preserves the VMware render queue; engine 1 owns an independent
 * copy queue, allocated only when requested. Copy nodes use the copy interface
 * and can remain open alongside a render submission. A node owns a monotonic
 * Metal event. begin/seal surround one admitted DMA buffer, independently of
 * encoder chunks and batch begin/submit. seal returns an owned token covering
 * every GPU command produced in that interval. poll reports only that token (1
 * pending, 0 completed, negative failed), even when later work is pending or
 * fails. release follows retirement, including aborts; it never cancels
 * committed work. Node destruction drains before releasing it. Serials are host
 * identities, never guest OS/FIFO/MOB fence values. */
enum { THUFUR_RENDER_ENGINE, THUFUR_COPY_ENGINE, THUFUR_ENGINE_COUNT };
typedef struct ThufurSVGA3DCompletion {
    uint32_t size;
    void *(*node)(void *, uint32_t engine, uint64_t completed);
    void (*destroy)(void *, void *node);
    int (*begin)(void *, void *node, uint64_t serial);
    int (*seal)(void *, void *node, void **token, void (*wake)(void *),
                void *opaque);
    int (*poll)(void *, void *token);
    void (*release)(void *, void *token);
} ThufurSVGA3DCompletion;
#endif
