#include "draw-internal.h"

static BOOL overlap(const MetalShaderAccess *a, const MetalShaderAccess *b)
{
    return a->resource && a->resource == b->resource &&
           a->first < b->first + b->count && b->first < a->first + a->count &&
           (uint64_t)a->layer < (uint64_t)b->layer + b->layers &&
           (uint64_t)b->layer < (uint64_t)a->layer + a->layers;
}

static void record(NSMutableData *__strong *accesses,
                   const MetalShaderAccess *access, size_t count)
{
    if (!*accesses) {
        *accesses =
            [NSMutableData dataWithCapacity:64 * sizeof(MetalShaderAccess)];
    }
    [*accesses appendBytes:access length:count * sizeof(*access)];
}

int sm5_order_graphics(MetalDraw *s)
{
    NSMutableData *accesses = nil;
    for (unsigned stage = 0; stage < 5; stage++) {
        for (unsigned i = 0; i < 2; i++) {
            NSData *bound =
                (i ? s->memoryTables[stage] : s->dxTables[stage]).accesses;
            if (bound.length) {
                record(&accesses, bound.bytes,
                       bound.length / sizeof(MetalShaderAccess));
            }
        }
    }
    if (s->expansion) {
        const ThufurGeometryDraw *draw = s->expansion;
        for (unsigned i = 0; i < THUFUR_ATTRIBUTES; i++) {
            MetalStreamBuffer *buffer =
                (__bridge MetalStreamBuffer *)draw->vertex_buffers[i];
            if (!buffer) {
                continue;
            }
            MetalShaderAccess access = {.resource = buffer.storage,
                                        .count = draw->vertex_lengths[i],
                                        .layers = 1};
            record(&accesses, &access, 1);
        }
        if (draw->fetch && draw->fetch->index_buffer) {
            const ThufurVertexFetch *fetch = draw->fetch;
            MetalStreamBuffer *buffer =
                (__bridge MetalStreamBuffer *)fetch->index_buffer;
            MetalShaderAccess access = {.resource = buffer.storage,
                                        .first = fetch->index_offset,
                                        .count = (uint64_t)fetch->count *
                                                 fetch->index_width,
                                        .layers = 1};
            record(&accesses, &access, 1);
        }
    }
    const MetalShaderAccess *current = accesses.bytes;
    size_t count = accesses.length / sizeof(*current);
    BOOL writes = NO;
    for (size_t i = 0; i < count; i++) {
        writes |= current[i].write;
    }
    s->shaderWrites = writes;
    /* Only a write can conflict, and most draws have none. */
    if (!writes && !s->r->encoding.shaderWrites) {
        s->shaderAccesses = accesses;
        return 0;
    }
    for (size_t i = 0; writes && i < count; i++) {
        for (size_t j = 0; j < i; j++) {
            if (current[i].write != current[j].write &&
                overlap(&current[i], &current[j])) {
                return -1;
            }
        }
    }
    NSData *pending = s->r->encoding.shaderAccesses;
    const MetalShaderAccess *prior = pending.bytes;
    size_t previous = pending.length / sizeof(*prior);
    for (size_t i = 0; i < count; i++) {
        for (size_t j = 0; j < previous; j++) {
            if ((current[i].write || prior[j].write) &&
                overlap(&current[i], &prior[j])) {
                /* Apple GPUs cannot wait for fragments within a render pass.
                 * Publish before either raster work or deferred vertex fetch.
                 */
                flush_render(s->r);
                s->shaderAccesses = accesses;
                return s->r->failed ? -4 : 0;
            }
        }
    }
    s->shaderAccesses = accesses;
    return 0;
}
