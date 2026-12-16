#include "completion-internal.h"

@implementation MetalSubmission
@end

@implementation MetalNode
@end

BOOL metal_encoder_status;

id<MTLCommandBuffer> new_command(id<MTLCommandQueue> queue, NSString *label)
{
    MTLCommandBufferDescriptor *descriptor = [MTLCommandBufferDescriptor new];
    if (metal_encoder_status) {
        descriptor.errorOptions =
            MTLCommandBufferErrorOptionEncoderExecutionStatus;
    }
    id<MTLCommandBuffer> command =
        [queue commandBufferWithDescriptor:descriptor];
    command.label = label;
    [command addCompletedHandler:^(id<MTLCommandBuffer> completed) {
      NSError *error = completed.error;
      if (!error) {
          return;
      }
      NSMutableString *detail = [NSMutableString
          stringWithFormat:@"%@: %@", completed.label, error.description];
      NSError *cause = error.userInfo[NSUnderlyingErrorKey];
      if (cause) {
          [detail appendFormat:@"; cause %@", cause.description];
      }
      for (id<MTLCommandBufferEncoderInfo> encoder in error
               .userInfo[MTLCommandBufferEncoderInfoErrorKey]) {
          if (encoder.errorState == MTLCommandEncoderErrorStateFaulted ||
              encoder.errorState == MTLCommandEncoderErrorStatePending) {
              [detail appendFormat:@"; encoder %@ %s in %@", encoder.label,
                                   encoder.errorState ==
                                           MTLCommandEncoderErrorStateFaulted
                                       ? "faulted"
                                       : "pending",
                                   [encoder.debugSignposts
                                       componentsJoinedByString:@" > "]];
          }
      }
      metal_report(THUFUR_REPORT_ERROR, detail.UTF8String,
                   "A GPU command buffer of %s failed", label.UTF8String);
    }];
    return command;
}

id<MTLCommandBuffer> ordered_command(MetalContext *r)
{
    id<MTLCommandBuffer> command = new_command(command_queue(r), @"render");
    if (r->orderValue) {
        [command encodeWaitForEvent:r->orderEvent value:r->orderValue];
    }
    return command;
}

id<MTLCommandQueue> command_queue(MetalContext *r)
{
    return r->submission ? r->submission.queue : r->queue;
}

/* Keep only completion state, not every retired buffer of a large DMA packet.
 * Handlers own the record until they finish; they never touch guest memory. */
static void track_submission(MetalSubmission *submission,
                             id<MTLCommandBuffer> command)
{
    if (submission) {
        @synchronized(submission) {
            submission.pending++;
        }
        [command addCompletedHandler:^(id<MTLCommandBuffer> completed) {
          @synchronized(submission) {
              submission.failed |=
                  completed.status != MTLCommandBufferStatusCompleted ||
                  completed.error != nil;
              submission.pending--;
          }
        }];
    }
}

void commit_command(MetalContext *r, id<MTLCommandBuffer> command)
{
    track_submission(r->submission, command);
    r->commits++;
    [command commit];
}

/* Called with the copy node locked. Markers have reserved credit because the
 * adapter admits at most two DMA buffers per node. */
void copy_commit(MetalNode *node, id<MTLCommandBuffer> command)
{
    track_submission(node.current, command);
    [node.commands addObject:command];
    [command commit];
}

void copy_retire(MetalNode *node)
{
    while (node.commands.count) {
        id<MTLCommandBuffer> command = node.commands.firstObject;
        if (command.status != MTLCommandBufferStatusCompleted &&
            command.status != MTLCommandBufferStatusError) {
            break;
        }
        /* Completed GPU status does not join its CPU handlers. They touch
         * only their submission record, never the node's encoding lock. */
        [command waitUntilCompleted];
        [node.commands removeObjectAtIndex:0];
    }
}

static void *node_create(void *opaque, uint32_t engine, uint64_t completed)
{
    MetalContext *r = (__bridge MetalContext *)opaque;
    @autoreleasepool {
        if (!r || engine >= THUFUR_ENGINE_COUNT) {
            return NULL;
        }
        @synchronized(context_lock(r)) {
            if (engine == THUFUR_COPY_ENGINE && !r->copyQueue) {
                r->copyQueue =
                    [r->device newCommandQueueWithMaxCommandBufferCount:
                                   METAL_PENDING_OPERATIONS];
            }
            MetalNode *node = [MetalNode new];
            node.owner = r;
            node.engine = engine;
            node.queue = engine == THUFUR_COPY_ENGINE ? r->copyQueue : r->queue;
            node.event = [r->device newSharedEvent];
            if (engine == THUFUR_COPY_ENGINE) {
                if (!copy_pipelines(node, r->device)) {
                    return NULL;
                }
                node.fence = [r->device newFence];
                node.commands = [NSMutableArray array];
                node.readQueue = dispatch_queue_create("Thufur Copy Readback",
                                                       DISPATCH_QUEUE_SERIAL);
                node.pixels = working_data(r, 8 * 1024 * 1024);
                node.scratch = working_buffer(r, node.pixels.length,
                                              MTLResourceStorageModeShared);
            }
            if (!node.event || !node.queue ||
                (engine == THUFUR_COPY_ENGINE &&
                 (!node.fill || !node.fence || !node.pixels ||
                  !node.scratch))) {
                return NULL;
            }
            node.event.signaledValue = completed;
            node.last = completed;
            return (__bridge_retained void *)node;
        }
    }
}

static void node_destroy(void *opaque, void *handle)
{
    MetalContext *r = (__bridge MetalContext *)opaque;
    MetalNode *node = (__bridge_transfer MetalNode *)handle;
    if (node.engine == THUFUR_COPY_ENGINE) {
        @autoreleasepool {
            if (node.readback) {
                dispatch_group_wait(node.readback->done, DISPATCH_TIME_FOREVER);
                copy_read_poll(opaque, handle);
            }
            @synchronized(node) {
                copy_flush(node);
            }
            /* Join completion handlers before the backend can be unloaded. */
            for (id<MTLCommandBuffer> command in node.commands) {
                [command waitUntilCompleted];
            }
            return;
        }
    }
    @synchronized(context_lock(r)) {
        drain(r);
        if (r->submission == node.current) {
            r->submission = nil;
        }
    }
}

static int node_begin(void *opaque, void *handle, uint64_t serial)
{
    MetalContext *r = (__bridge MetalContext *)opaque;
    MetalNode *node = (__bridge MetalNode *)handle;
    if (node.engine == THUFUR_COPY_ENGINE) {
        @autoreleasepool {
            @synchronized(node) {
                if (node.owner != r || node.current || !serial ||
                    serial <= node.last) {
                    return -1;
                }
                copy_retire(node);
                MetalSubmission *submission = [MetalSubmission new];
                submission.event = node.event;
                submission.queue = node.queue;
                submission.engine = node.engine;
                submission.serial = serial;
                node.current = submission;
                node.last = serial;
                return 0;
            }
        }
    }
    @synchronized(context_lock(r)) {
        if (!node || node.current || r->submission || !serial ||
            serial <= node.last) {
            return -1;
        }
        flush_render(r);
        if (retire_pending(r, NO)) {
            return -4;
        }
        MetalSubmission *submission = [MetalSubmission new];
        submission.event = node.event;
        submission.queue = node.queue;
        submission.engine = node.engine;
        submission.serial = serial;
        node.current = r->submission = submission;
        node.last = serial;
        r->drawThread = pthread_self();
        r->drawEpoch++;
        r->drawScope = YES;
        return 0;
    }
}

static int node_seal(void *opaque, void *handle, void **token,
                     void (*wake)(void *), void *data)
{
    MetalContext *r = (__bridge MetalContext *)opaque;
    MetalNode *node = (__bridge MetalNode *)handle;
    if (node.engine == THUFUR_COPY_ENGINE) {
        @autoreleasepool {
            @synchronized(node) {
                if (node.owner != r || !token || !node.current) {
                    return -1;
                }
                MetalSubmission *submission = node.current;
                int status = copy_flush(node);
                if (status) {
                    @synchronized(submission) {
                        submission.failed = YES;
                    }
                }
                copy_retire(node);
                @synchronized(submission) {
                    if (!node.commands.count && !submission.pending) {
                        /* CPU-only packets share the completed GPU prefix. */
                        submission.serial = node.event.signaledValue;
                        submission.sealed = YES;
                        *token = (__bridge_retained void *)submission;
                        node.current = nil;
                        if (wake) {
                            wake(data);
                        }
                        return 0;
                    }
                }
                id<MTLCommandBuffer> marker =
                    new_command(node.queue, @"copy marker");
                if (marker) {
                    [marker encodeSignalEvent:node.event
                                        value:submission.serial];
                    if (wake) {
                        [marker addCompletedHandler:^(
                                    id<MTLCommandBuffer> command) {
                          (void)command;
                          wake(data);
                        }];
                    }
                    copy_commit(node, marker);
                }
                @synchronized(submission) {
                    submission.failed |= !marker;
                    submission.sealed = YES;
                }
                *token = (__bridge_retained void *)submission;
                node.current = nil;
                return 0;
            }
        }
    }
    @autoreleasepool {
        @synchronized(context_lock(r)) {
            if (!token || !node.current || r->submission != node.current) {
                return -1;
            }
            r->drawScope = NO;
            /* A rejected queued draw fails the packet that carried it. */
            int rejected = atomic_exchange(&r->drawFailure, 0) ? 1 : 0;
            flush_render(r);
            MetalSubmission *submission = node.current;
            @synchronized(submission) {
                if (!r->pending.count && !submission.pending) {
                    /* Tokens carry the completed GPU prefix; node.last keeps
                     * the admitted packet serial. No new marker is needed. */
                    submission.serial = node.event.signaledValue;
                    submission.failed |= r->failed;
                    submission.sealed = YES;
                    r->failed = NO;
                    *token = (__bridge_retained void *)submission;
                    node.current = r->submission = nil;
                    if (wake) {
                        wake(data);
                    }
                    return rejected;
                }
            }
            id<MTLCommandBuffer> marker =
                new_command(command_queue(r), @"render marker");
            if (marker) {
                [marker encodeSignalEvent:node.event value:submission.serial];
            }
            if (marker && wake) {
                [marker addCompletedHandler:^(id<MTLCommandBuffer> command) {
                  (void)command;
                  wake(data);
                }];
            }
            if (marker) {
                commit_command(r, marker);
                MetalPending *pending = [MetalPending new];
                pending.command = marker;
                pending.submission = submission;
                [r->pending addObject:pending];
                r->commands++;
            }
            @synchronized(submission) {
                submission.failed |= !marker || r->failed;
                submission.sealed = YES;
            }
            r->failed = NO;
            *token = (__bridge_retained void *)submission;
            node.current = r->submission = nil;
            return rejected;
        }
    }
}

static int token_poll(void *opaque, void *handle)
{
    (void)opaque;
    MetalSubmission *submission = (__bridge MetalSubmission *)handle;
    if (!submission) {
        return -1;
    }
    @synchronized(submission) {
        if (!submission.sealed || submission.pending) {
            return 1;
        }
        return submission.failed                                     ? -4
               : submission.event.signaledValue >= submission.serial ? 0
                                                                     : 1;
    }
}

static void token_release(void *opaque, void *handle)
{
    (void)opaque;
    MetalSubmission *submission = (__bridge_transfer MetalSubmission *)handle;
    (void)submission;
}

EXPORT const ThufurSVGA3DCompletion *thufur_svga3d_completion(void)
{
    static const ThufurSVGA3DCompletion api = {
        sizeof(api), node_create, node_destroy, node_begin,
        node_seal,   token_poll,  token_release};
    return &api;
}
