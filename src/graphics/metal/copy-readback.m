#include "completion-internal.h"

void *copy_read_buffer(void *opaque, void *handle, size_t bytes)
{
    MetalNode *node = (__bridge MetalNode *)handle;
    return node && node.owner == (__bridge MetalContext *)opaque &&
                   node.engine == THUFUR_COPY_ENGINE &&
                   bytes <= node.pixels.length
               ? node.pixels.mutableBytes
               : NULL;
}

int copy_read_begin(void *opaque, void *handle, uint32_t sid, uint32_t face,
                    uint32_t level, const ThufurTransferPlan *plan,
                    uint32_t count, void *pixels, size_t bytes)
{
    @autoreleasepool {
        MetalContext *r = (__bridge MetalContext *)opaque;
        MetalNode *node = (__bridge MetalNode *)handle;
        if (!pixels || pixels != copy_read_buffer(opaque, handle, bytes)) {
            return -1;
        }
        int status = copy_poll(opaque, handle);
        if (status) {
            return status;
        }
        /* Definitions belong to the frontend; workers hold immutable native
         * storage. Keep the completed source pinned until its read finishes. */
        MetalSurface *surface = surface_at(r, sid);
        if (!completed_regions_valid(surface, face, level, plan, count,
                                     bytes)) {
            return -1;
        }
        @synchronized(node) {
            if (node.readback) {
                return -1;
            }
            MetalReadback *job = [MetalReadback new];
            job->done = dispatch_group_create();
            node.readback = job;
            struct {
                ThufurTransferPlan planes[2];
            } captured = {.planes = {*plan}};
            if (surface.format == 44) {
                captured.planes[1] = plan[1];
            }
            NSDictionary *programs =
                surface.samples > 1 ? [r->multisampleReads copy] : nil;
            MetalResident *resident = r->resident[@(sid)];
            node.readResident = resident;
            if (resident) {
                atomic_store_explicit(&resident->copyPinned, true,
                                      memory_order_release);
            }
            /* Shared color reads touch only completed CPU-visible storage.
             * Keep bounded tiles inline: dispatching each tiny array layer
             * can otherwise exhaust the guest's paging timeout. */
            if (!surface.depthTexture && surface.samples <= 1) {
                job->result = read_completed_regions(
                    surface, node.queue, node.scratch, programs, face, level,
                    captured.planes, count, pixels, bytes);
                return 0;
            }
            MetalSubmission *submission = node.current;
            @synchronized(submission) {
                submission.pending++;
            }
            dispatch_group_async(job->done, node.readQueue, ^{
              @autoreleasepool {
                  job->result = read_completed_regions(
                      surface, node.queue, node.scratch, programs, face, level,
                      captured.planes, count, pixels, bytes);
                  @synchronized(submission) {
                      submission.failed |= job->result != 0;
                      submission.pending--;
                  }
              }
            });
            return 0;
        }
    }
}

int copy_read_poll(void *opaque, void *handle)
{
    MetalNode *node = (__bridge MetalNode *)handle;
    if (!node || node.owner != (__bridge MetalContext *)opaque ||
        node.engine != THUFUR_COPY_ENGINE) {
        return -1;
    }
    @synchronized(node) {
        MetalReadback *job = node.readback;
        if (!job) {
            return -1;
        }
        if (dispatch_group_wait(job->done, DISPATCH_TIME_NOW)) {
            return 1;
        }
        int result = job->result;
        MetalResident *resident = node.readResident;
        if (resident) {
            atomic_store_explicit(&resident->copyPinned, false,
                                  memory_order_release);
        }
        node.readResident = nil;
        node.readback = nil;
        return result;
    }
}

int copy_filled(void *opaque, void *handle, uint64_t *value)
{
    MetalStreamBuffer *buffer = (__bridge MetalStreamBuffer *)handle;
    if (!opaque || !buffer || !value) {
        return -1;
    }
    /* The device's source dependency covers this shared GPU counter too. */
    memcpy(value, buffer.filled.contents, sizeof(*value));
    return *value <= buffer.storage.length ? 0 : -4;
}
