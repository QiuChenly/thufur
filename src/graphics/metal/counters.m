#include "internal.h"

int sm5_counter_create(void *opaque, uint32_t value, void **handle)
{
    @autoreleasepool {
        MetalContext *r = (__bridge MetalContext *)opaque;
        if (!r || !handle) {
            return -1;
        }
        @synchronized(context_lock(r)) {
            if (r->failed) {
                return -4;
            }
            id<MTLBuffer> buffer =
                [r->device newBufferWithLength:4
                                       options:MTLResourceStorageModeShared];
            if (!buffer) {
                return -3;
            }
            /* Counters retain authoritative GPU results, as query buffers do.
             */
            int result = track_query(r, buffer);
            if (result) {
                return result;
            }
            memcpy(buffer.contents, &value, 4);
            *handle = (__bridge_retained void *)buffer;
            return 0;
        }
    }
}

void sm5_counter_release(void *handle)
{
    CFBridgingRelease(handle);
}

int sm5_counter_read(void *opaque, void *handle, uint32_t *value)
{
    @autoreleasepool {
        MetalContext *r = (__bridge MetalContext *)opaque;
        id<MTLBuffer> counter = (__bridge id<MTLBuffer>)handle;
        if (!r || !counter || !value) {
            return -1;
        }
        @synchronized(context_lock(r)) {
            if (drain(r)) {
                return -4;
            }
            memcpy(value, counter.contents, 4);
            return 0;
        }
    }
}

int sm5_counter_reset(void *opaque, void *handle, uint32_t value)
{
    @autoreleasepool {
        MetalContext *r = (__bridge MetalContext *)opaque;
        id<MTLBuffer> counter = (__bridge id<MTLBuffer>)handle;
        if (!r || !counter) {
            return -1;
        }
        @synchronized(context_lock(r)) {
            if (r->failed) {
                return -4;
            }
            id<MTLBuffer> input =
                working_input(r, &value, 4, MTLResourceStorageModeShared);
            if (!input) {
                return -3;
            }
            id<MTLCommandBuffer> command = operation_command(r);
            id<MTLBlitCommandEncoder> encoder = [command blitCommandEncoder];
            if (!encoder) {
                return -4;
            }
            [encoder copyFromBuffer:input
                       sourceOffset:0
                           toBuffer:counter
                  destinationOffset:0
                               size:4];
            [encoder endEncoding];
            return submit_batched(r, command);
        }
    }
}

int sm5_counter_copy(void *opaque, void *handle, void *output, uint32_t offset)
{
    @autoreleasepool {
        MetalContext *r = (__bridge MetalContext *)opaque;
        id<MTLBuffer> counter = (__bridge id<MTLBuffer>)handle;
        MetalStreamBuffer *buffer = (__bridge MetalStreamBuffer *)output;
        if (!r || !counter || !buffer || offset & 3 ||
            (uint64_t)offset + 4 > buffer.storage.length) {
            return -1;
        }
        @synchronized(context_lock(r)) {
            if (r->failed) {
                return -4;
            }
            id<MTLCommandBuffer> command = operation_command(r);
            id<MTLBlitCommandEncoder> encoder = [command blitCommandEncoder];
            if (!encoder) {
                return -4;
            }
            [encoder copyFromBuffer:counter
                       sourceOffset:0
                           toBuffer:buffer.storage
                  destinationOffset:offset
                               size:4];
            [encoder endEncoding];
            return submit_batched(r, command);
        }
    }
}
