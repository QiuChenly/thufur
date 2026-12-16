#include "internal.h"
#include "thufur/pixels.h"

@implementation MetalReadback
@end

int readback_begin(void *opaque, uint32_t sid, uint32_t face, uint32_t level,
                   const ThufurTransferPlan *plan, uint32_t count, size_t bytes,
                   void (*notify)(void *), void *user)
{
    MetalContext *r = (__bridge MetalContext *)opaque;
    if (!r || !notify || !bytes || bytes > thufur_transient_bytes()) {
        return -1;
    }
    @autoreleasepool {
        @synchronized(context_lock(r)) {
            MetalSurface *s =
                color_regions(r, sid, face, level, plan, count, bytes);
            if (r->failed) {
                return -4;
            }
            if (!s || (r->readback && dispatch_group_wait(r->readback->done,
                                                          DISPATCH_TIME_NOW))) {
                return -1;
            }
            size_t old = r->readback ? r->readback->pixels.length : 0;
            flush_render(r);
            if (retire_pending(r, NO)) {
                return -4;
            }
            int reserved = reserve_working(r, MAX(old, bytes) - old);
            if (reserved) {
                return reserved;
            }
            MetalReadback *job = r->readback ?: [MetalReadback new];
            if (old < bytes) {
                job->pixels = nil;
            }
            job->pixels =
                old >= bytes
                    ? r->readback->pixels
                    : working_buffer(r, bytes, MTLResourceStorageModeShared);
            if (!job->pixels) {
                return -3;
            }
            if (!job->done) {
                job->done = dispatch_group_create();
            }
            job->result = 0;
            job->reported = NO;
            job->waitNs = job->readNs = 0;
            job->bytes = bytes;
            id<MTLTexture> texture = s.texture;
            BOOL opaquePixels = s.format == 1 && !s.atomicViews;
            id<MTLCommandBuffer> barrier = r->pending.lastObject.command;
            r->readback = job;
            /* Below 2 MiB, an idle CPU read beats a GPU round trip. */
            BOOL profile = r->profile;
            if (!barrier && bytes <= 2 * 1024 * 1024) {
                uint64_t started = profile ? now_ns() : 0;
                read_color_regions(texture, opaquePixels, face, level, plan,
                                   count, job->pixels.contents);
                if (profile) {
                    job->readNs = now_ns() - started;
                }
                return 0;
            }
            /* Queue order replaces CPU detiling. The group joins the entire
             * worker before backend unloading; guest memory stays with the VMM.
             */
            id<MTLCommandBuffer> command = ordered_command(r);
            id<MTLBlitCommandEncoder> encoder = [command blitCommandEncoder];
            if (!command || !encoder) {
                return -3;
            }
            size_t offset = 0;
            for (uint32_t i = 0; i < count; i++) {
                const ThufurTransferRect *box = &plan->rects[i];
                MTLOrigin origin = MTLOriginMake(
                    box->surface_offset % plan->surface_stride / 4,
                    box->surface_offset / plan->surface_stride, 0);
                MTLSize size = MTLSizeMake(box->row_bytes / 4, box->rows, 1);
                size_t span = (size_t)box->row_bytes * box->rows;
                [encoder copyFromTexture:texture
                                 sourceSlice:face
                                 sourceLevel:level
                                sourceOrigin:origin
                                  sourceSize:size
                                    toBuffer:job->pixels
                           destinationOffset:offset
                      destinationBytesPerRow:box->row_bytes
                    destinationBytesPerImage:span];
                offset += span;
            }
            [encoder endEncoding];
            commit_command(r, command);
            dispatch_group_async(job->done, r->workQueue, ^{
              @autoreleasepool {
                  uint64_t started = profile ? now_ns() : 0;
                  [command waitUntilCompleted];
                  if (profile) {
                      job->waitNs = now_ns() - started;
                      profile_gpu(command);
                  }
                  if (command.status != MTLCommandBufferStatusCompleted ||
                      command.error ||
                      (barrier &&
                       (barrier.status != MTLCommandBufferStatusCompleted ||
                        barrier.error))) {
                      job->result = -4;
                  } else if (opaquePixels) {
                      started = profile ? now_ns() : 0;
                      thufur_pixels_opaque(job->pixels.contents, bytes);
                      if (profile) {
                          job->readNs = now_ns() - started;
                      }
                  }
              }
            });
            dispatch_async(r->workQueue, ^{
              notify(user);
            });
            r->commands++;
            return 0;
        }
    }
}

int readback_poll(void *opaque, const void **pixels)
{
    MetalContext *r = (__bridge MetalContext *)opaque;
    if (!r || !pixels) {
        return -1;
    }
    @synchronized(context_lock(r)) {
        MetalReadback *job = r->readback;
        if (!job) {
            return -1;
        }
        if (dispatch_group_wait(job->done, DISPATCH_TIME_NOW)) {
            return 1;
        }
        if (!job->reported && r->profile) {
            r->profileReadbackWaitNs += job->waitNs;
            r->profileReadbackNs += job->readNs;
            r->profileReadbackBytes += job->bytes;
        }
        job->reported = YES;
        r->failed |= job->result != 0;
        *pixels = job->result ? NULL : job->pixels.contents;
        return job->result;
    }
}
