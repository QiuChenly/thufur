#include "completion-internal.h"
#include "thufur/svga3d/copy.h"
#include "copy-source.h"

typedef struct {
    uint64_t offset;
    uint32_t value, padding;
} CopyWrite;

_Static_assert(sizeof(CopyWrite) == 16, "Metal copy-write stride");

BOOL copy_pipelines(MetalNode *node, id<MTLDevice> device)
{
    NSError *error = nil;
    id<MTLLibrary> library = builtin_library(device, @(copy_source), "copy");
    if (library) {
        node.fill = [device newComputePipelineStateWithFunction:
                                [library newFunctionWithName:@"copy_fill"]
                                                          error:&error];
        node.write = [device newComputePipelineStateWithFunction:
                                 [library newFunctionWithName:@"copy_write"]
                                                           error:&error];
    }
    if (!node.fill || !node.write) {
        metal_report(THUFUR_REPORT_ERROR,
                     error.description.UTF8String ?: "allocation failed",
                     "Building the built-in copy pipeline failed");
    }
    return node.fill && node.write;
}

/* Idle shared storage needs no GPU dispatch: a page table store or a page's
 * fill would otherwise cost a round trip behind the guest's rendering. Prior
 * commands and asynchronous readbacks keep the ordered GPU path. */
static BOOL copy_idle(MetalNode *node)
{
    @synchronized(node.current) {
        return !node.commands.count && !node.readback && !node.current.pending;
    }
}

/* The caller owns the node lock. Scratch stays immutable until this upload
 * completes; overlapping or descending stores start a later ordered batch. */
int copy_flush(MetalNode *node)
{
    if (!node.fillCount) {
        return 0;
    }
    copy_retire(node);
    if (copy_idle(node)) {
        CopyWrite *writes = node.scratch.contents;
        uint8_t *destination = node.fillTarget.contents;
        for (size_t i = 0; i < node.fillCount; i++) {
            memcpy(destination + writes[i].offset, &writes[i].value, 4);
        }
        node.fillCount = 0;
        node.fillTarget = nil;
        return 0;
    }
    id<MTLCommandBuffer> command = new_command(node.queue, @"copy");
    id<MTLComputeCommandEncoder> encoder = [command computeCommandEncoder];
    profile_name(encoder, "copy");
    if (!encoder) {
        node.fillCount = 0;
        node.fillTarget = nil;
        @synchronized(node.current) {
            node.current.failed = YES;
        }
        return -3;
    }
    if (node.encoded) {
        [encoder waitForFence:node.fence];
    }
    [encoder setComputePipelineState:node.write];
    [encoder setBuffer:node.fillTarget offset:0 atIndex:0];
    [encoder setBuffer:node.scratch offset:0 atIndex:1];
    [encoder dispatchThreads:MTLSizeMake(node.fillCount, 1, 1)
        threadsPerThreadgroup:MTLSizeMake(node.write.threadExecutionWidth, 1,
                                          1)];
    [encoder updateFence:node.fence];
    [encoder endEncoding];
    node.encoded = YES;
    copy_commit(node, command);
    node.fillUpload = command;
    node.fillCount = 0;
    node.fillTarget = nil;
    return 0;
}

/* Segment storage is stable through node destruction. Resource coherence and
 * cross-node dependencies belong to the device, before these bounded calls. */
static BOOL range(id<MTLBuffer> buffer, uint64_t offset, uint64_t bytes)
{
    return buffer && bytes && !((offset | bytes) & 3) &&
           offset <= buffer.length && bytes <= buffer.length - offset;
}

int copy_segment(void *opaque, void *handle, id<MTLBuffer> buffer,
                 uint64_t source, uint64_t destination, uint64_t bytes)
{
    @autoreleasepool {
        MetalNode *node = (__bridge MetalNode *)handle;
        if (!node || node.owner != (__bridge MetalContext *)opaque ||
            node.engine != THUFUR_COPY_ENGINE ||
            !range(buffer, source, bytes) ||
            !range(buffer, destination, bytes) ||
            (source < destination + bytes && destination < source + bytes)) {
            return -1;
        }
        @synchronized(node) {
            if (!node.current) {
                return -1;
            }
            copy_retire(node);
            int status = copy_flush(node);
            if (status) {
                return status;
            }
            if (node.commands.count >= COPY_PENDING_LIMIT) {
                return 1;
            }
            id<MTLCommandBuffer> command = new_command(node.queue, @"copy");
            id<MTLBlitCommandEncoder> encoder = [command blitCommandEncoder];
            if (!encoder) {
                return -3;
            }
            /* The shared placement heap is untracked. Preserve dependencies
             * between copy and fill passes, including separate command buffers.
             */
            if (node.encoded) {
                [encoder waitForFence:node.fence];
            }
            [encoder copyFromBuffer:buffer
                       sourceOffset:source
                           toBuffer:buffer
                  destinationOffset:destination
                               size:bytes];
            [encoder updateFence:node.fence];
            [encoder endEncoding];
            node.encoded = YES;
            copy_commit(node, command);
            return 0;
        }
    }
}

int fill_segment(void *opaque, void *handle, id<MTLBuffer> buffer,
                 uint64_t offset, uint64_t bytes, uint32_t pattern)
{
    @autoreleasepool {
        MetalNode *node = (__bridge MetalNode *)handle;
        if (!node || node.owner != (__bridge MetalContext *)opaque ||
            node.engine != THUFUR_COPY_ENGINE ||
            !range(buffer, offset, bytes) || bytes / 4 > UINT32_MAX) {
            return -1;
        }
        @synchronized(node) {
            if (!node.current) {
                return -1;
            }
            copy_retire(node);
            if (node.commands.count >= COPY_PENDING_LIMIT) {
                return 1;
            }
            if (bytes <= 256) {
                if (node.readback) {
                    return 1;
                }
                if (node.fillCount &&
                    (node.fillTarget != buffer || offset < node.fillEnd ||
                     node.fillCount + bytes / 4 >
                         node.scratch.length / sizeof(CopyWrite))) {
                    int status = copy_flush(node);
                    if (status) {
                        return status;
                    }
                }
                if (node.fillUpload) {
                    MTLCommandBufferStatus status = node.fillUpload.status;
                    if (status == MTLCommandBufferStatusError) {
                        return -4;
                    }
                    if (status != MTLCommandBufferStatusCompleted) {
                        return 1;
                    }
                    node.fillUpload = nil;
                }
                CopyWrite *writes = node.scratch.contents;
                for (uint64_t at = 0; at < bytes; at += 4) {
                    writes[node.fillCount++] =
                        (CopyWrite){offset + at, pattern, 0};
                }
                node.fillTarget = buffer;
                node.fillEnd = offset + bytes;
                return 0;
            }
            int status = copy_flush(node);
            if (status) {
                return status;
            }
            if (bytes <= COPY_CPU_FILL_BYTES && copy_idle(node)) {
                memset_pattern4((uint8_t *)buffer.contents + offset, &pattern,
                                bytes);
                return 0;
            }
            if (node.commands.count >= COPY_PENDING_LIMIT) {
                return 1;
            }
            id<MTLCommandBuffer> command = new_command(node.queue, @"copy");
            id<MTLComputeCommandEncoder> encoder =
                [command computeCommandEncoder];
            profile_name(encoder, "copy");
            if (!encoder) {
                return -3;
            }
            if (node.encoded) {
                [encoder waitForFence:node.fence];
            }
            [encoder setComputePipelineState:node.fill];
            [encoder setBuffer:buffer offset:offset atIndex:0];
            [encoder setBytes:&pattern length:sizeof(pattern) atIndex:1];
            [encoder dispatchThreads:MTLSizeMake(bytes / 4, 1, 1)
                threadsPerThreadgroup:MTLSizeMake(
                                          node.fill.threadExecutionWidth, 1,
                                          1)];
            [encoder updateFence:node.fence];
            [encoder endEncoding];
            node.encoded = YES;
            copy_commit(node, command);
            return 0;
        }
    }
}

int copy_poll(void *opaque, void *handle)
{
    @autoreleasepool {
        MetalNode *node = (__bridge MetalNode *)handle;
        if (!node || node.owner != (__bridge MetalContext *)opaque ||
            node.engine != THUFUR_COPY_ENGINE) {
            return -1;
        }
        @synchronized(node) {
            int status = copy_flush(node);
            if (status) {
                return status;
            }
            MetalSubmission *submission = node.current;
            if (!submission) {
                return -1;
            }
            @synchronized(submission) {
                return submission.pending ? 1 : submission.failed ? -4 : 0;
            }
        }
    }
}
