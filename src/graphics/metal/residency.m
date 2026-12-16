#include "internal.h"
#include "thufur/svga3d/residency.h"
#include "thufur/svga3d/image-io.h"
#include "thufur/pixels.h"

@implementation MetalResident
@end

/* The adapter pauses graphics decoding while a job's draw is pending. During a
 * pressure handoff the worker parks without unwinding its encoded operation.
 * Only its frontend callback may enter the context through the service monitor;
 * all other callers retain the ordinary rendering monitor. */
static _Thread_local void *servicing, *worker;

static inline uint32_t touch_slot(uint32_t sid)
{
    return (sid * 0x9e3779b1u) >> 18;
}

static void apply_touch(MetalContext *r, uint32_t sid)
{
    MetalResident *entry = r->resident[@(sid)];
    if (entry) {
        entry.lastUse = ++r->workingClock;
        [r->residentPins addObject:entry];
    }
}

void draw_touches_flush(MetalContext *r)
{
    unsigned count = r->drawTouchCount;
    if (!count) {
        return;
    }
    r->drawTouchCount = 0;
    NSData *sids = [NSData dataWithBytes:r->drawTouches length:count * 4];
    void (^apply)(void) = ^{
      @synchronized(context_lock(r)) {
          const uint32_t *values = sids.bytes;
          for (unsigned i = 0; i < count; i++) {
              apply_touch(r, values[i]);
          }
      }
    };
    if (atomic_load(&r->drawQueued)) {
        draw_queue_add(r, apply);
    } else {
        apply();
    }
}

void draw_queue_add(MetalContext *r, void (^work)(void))
{
    atomic_fetch_add(&r->drawQueued, 1);
    dispatch_group_async(r->drawGroup, r->drawQueue, ^{
      @autoreleasepool {
          work();
      }
      atomic_fetch_sub(&r->drawQueued, 1);
    });
}

void draw_queue_fail(MetalContext *r, int status)
{
    int expected = 0;
    atomic_compare_exchange_strong(&r->drawFailure, &expected, status);
}

/* Work behind queued draws reports at the packet's seal, like the draws. */
BOOL draw_queue_status(MetalContext *r, int (^work)(void))
{
    if (!r || !atomic_load(&r->drawQueued)) {
        return NO;
    }
    draw_queue_add(r, ^{
      int status = work();
      if (status) {
          draw_queue_fail(r, status);
      }
    });
    return YES;
}

static void draw_queue_wait(MetalContext *r, BOOL discard)
{
    while (atomic_load(&r->drawQueued)) {
        /* The worker may be parked on an eviction only this thread can run. */
        resident_service(r, discard);
        dispatch_group_wait(r->drawGroup,
                            dispatch_time(DISPATCH_TIME_NOW, 1000000));
    }
}

void draw_queue_discard(MetalContext *r)
{
    draw_queue_wait(r, YES);
}

void context_join(MetalContext *r)
{
    if (r && servicing != (__bridge void *)r &&
        pthread_equal(pthread_self(), r->drawThread)) {
        draw_touches_flush(r);
        draw_queue_wait(r, NO);
    }
}

id context_lock(MetalContext *r)
{
    if (r && (r->drawTouchCount || atomic_load(&r->drawQueued))) {
        context_join(r);
    }
    return r && servicing == (__bridge void *)r ? r->residentMonitor : r;
}

void resident_worker(MetalContext *r, BOOL enter)
{
    worker = enter ? (__bridge void *)r : NULL;
}

uint64_t resident_bytes(MetalContext *r, BOOL external)
{
    return external ? r->residentExternalBytes : r->residentNativeBytes;
}

void resident_storage(MetalContext *r, uint32_t sid, uint64_t oldBytes,
                      uint64_t bytes)
{
    MetalResident *entry = r->resident[@(sid)];
    if (entry) {
        entry.native = entry.native - oldBytes + bytes;
        r->residentNativeBytes = r->residentNativeBytes - oldBytes + bytes;
    }
}

MetalResident *resident_oldest(MetalContext *r)
{
    if (worker != (__bridge void *)r &&
        [NSThread currentThread] != r->residentThread) {
        return nil;
    }
    MetalResident *oldest = nil;
    for (MetalResident *entry in r->resident.objectEnumerator) {
        MTLCommandBufferStatus status = entry.command.status;
        BOOL pinned =
            entry.busy ||
            (r->drawScope &&
             atomic_load(&r->drawTouched[touch_slot(entry.sid)]) ==
                 r->drawEpoch) ||
            atomic_load_explicit(&entry->displayPinned, memory_order_acquire) ||
            atomic_load_explicit(&entry->copyPinned, memory_order_acquire) ||
            [r->residentPins containsObject:entry] ||
            (entry.command && status != MTLCommandBufferStatusCompleted &&
             status != MTLCommandBufferStatusError);
        MetalSurface *image = surface_at(r, entry.sid);
        pinned |= derived_pinned(r, image.depthCopy) ||
                  derived_pinned(r, image.srgbCopy) ||
                  derived_pinned(r, image.borderCopy);
        if (!pinned && (entry.external || entry.native) &&
            (!oldest || entry.lastUse < oldest.lastUse)) {
            oldest = entry;
        }
    }
    return oldest;
}

static int evict_frontend(MetalContext *r, MetalResident *entry)
{
    /* A flip can pin a worker's selected victim while its frontend request
     * is queued. Retry selection before touching that primary's realization. */
    if (atomic_load_explicit(&entry->displayPinned, memory_order_acquire) ||
        atomic_load_explicit(&entry->copyPinned, memory_order_acquire)) {
        return 1;
    }
    uint64_t before = entry.external + entry.native;
    entry.busy++;
    uint64_t scope = r->workingScope, bytes = r->workingBytes;
    r->workingScope = ++r->workingSerial;
    r->workingBytes = 0;
    int result;
    @try {
        result = r->residentEvict(r->residentUser, entry.sid);
    } @finally {
        r->workingScope = scope;
        r->workingBytes = bytes;
        entry.busy--;
    }
    if (!result && r->resident[@(entry.sid)] == entry &&
        entry.external + entry.native >= before) {
        char detail[32];
        snprintf(detail, sizeof(detail), "surface %u", entry.sid);
        metal_report(THUFUR_REPORT_ERROR, detail,
                     "Releasing a surface from the working set failed");
        return -4;
    }
    if (!result && r->profile) {
        fprintf(stderr, "thufur_metal residency_evict sid=%u bytes=%llu\n",
                entry.sid, before);
    }
    return result;
}

int resident_evict(MetalContext *r, MetalResident *entry)
{
    if (!r->residentEvict) {
        return -2;
    }
    if (worker != (__bridge void *)r) {
        return [NSThread currentThread] == r->residentThread
                   ? evict_frontend(r, entry)
                   : -2;
    }
    MetalJob *job = r.job ?: r->drawJob;
    [job->pressure lock];
    job->pressureSid = entry.sid;
    job->pressurePending = YES;
    if (job->notify) {
        job->notify(job->user);
    }
    while (job->pressurePending) {
        [job->pressure wait];
    }
    int result = job->pressureResult;
    [job->pressure unlock];
    return result;
}

void resident_service(MetalContext *r, BOOL discard)
{
    MetalJob *job = r.job ?: r->drawJob;
    BOOL frontend = [NSThread currentThread] == r->residentThread;
    if (!job || !job->pressure || (!frontend && !discard)) {
        return;
    }
    [job->pressure lock];
    if (job->pressurePending) {
        void *previous = servicing;
        servicing = (__bridge void *)r;
        @try {
            /* A foreign-thread teardown may join the worker, but cannot run
             * a callback that owns frontend memory. Wake the parked request
             * with a failure instead; teardown then releases its storage. */
            MetalResident *entry =
                frontend ? r->resident[@(job->pressureSid)] : nil;
            job->pressureResult = entry ? evict_frontend(r, entry) : -4;
        } @finally {
            servicing = previous;
            job->pressurePending = NO;
            [job->pressure signal];
        }
    }
    [job->pressure unlock];
}

static int configure(void *opaque, int (*evict)(void *, uint32_t), void *user)
{
    @autoreleasepool {
        MetalContext *r = (__bridge MetalContext *)opaque;
        if (!r || !evict) {
            return -1;
        }
        @synchronized(context_lock(r)) {
            if (r->residentEvict || r.job) {
                return -1;
            }
            r->residentEvict = evict;
            r->residentUser = user;
            r->residentThread = [NSThread currentThread];
            return 0;
        }
    }
}

static int update(void *opaque, uint32_t sid, uint64_t external)
{
    @autoreleasepool {
        MetalContext *r = (__bridge MetalContext *)opaque;
        if (!r || !r->residentEvict || sid == UINT32_MAX) {
            return -1;
        }
        @synchronized(context_lock(r)) {
            MetalResident *entry = r->resident[@(sid)];
            BOOL created = !entry;
            if (created) {
                entry = [MetalResident new];
                entry.sid = sid;
                entry.native = surface_at(r, sid).bytes;
                r->residentNativeBytes += entry.native;
                r->resident[@(sid)] = entry;
            }
            entry.busy++;
            int status = 0;
            @try {
                if (!r->imagePixels) {
                    extern const ThufurSVGA3DImageWorkspace *
                    thufur_svga3d_image_workspace(void);
                    const ThufurSVGA3DImageWorkspace *io =
                        thufur_svga3d_image_workspace();
                    if (!io->acquire(opaque)) {
                        status = -2;
                    } else {
                        io->release(opaque);
                    }
                }
                if (!status && external > entry.external) {
                    status = reserve_working(r, external - entry.external);
                }
                if (!status) {
                    r->residentExternalBytes =
                        r->residentExternalBytes - entry.external + external;
                    entry.external = external;
                    entry.lastUse = ++r->workingClock;
                    [r->residentPins addObject:entry];
                } else if (created) {
                    r->residentNativeBytes -= entry.native;
                    [r->resident removeObjectForKey:@(sid)];
                }
            } @finally {
                entry.busy--;
            }
            return status;
        }
    }
}

static int remove_entry(void *opaque, uint32_t sid)
{
    @autoreleasepool {
        MetalContext *r = (__bridge MetalContext *)opaque;
        if (!r) {
            return -1;
        }
        @synchronized(context_lock(r)) {
            MetalResident *entry = r->resident[@(sid)];
            if (surface_at(r, sid) || entry.buffer) {
                return -1;
            }
            if (entry) {
                r->residentNativeBytes -= entry.native;
                r->residentExternalBytes -= entry.external;
                [r->resident removeObjectForKey:@(sid)];
                [r->residentPins removeObject:entry];
            }
            return 0;
        }
    }
}

static int command_now(MetalContext *r, bool begin, NSThread *thread);
static int command(void *opaque, bool begin)
{
    MetalContext *r = (__bridge MetalContext *)opaque;
    NSThread *thread = [NSThread currentThread];
    if (r) {
        draw_touches_flush(r);
    }
    return draw_queue_status(r,
                             ^{
                               return command_now(r, begin, thread);
                             })
               ? 0
               : command_now(r, begin, thread);
}

static int command_now(MetalContext *r, bool begin, NSThread *thread)
{
    @autoreleasepool {
        if (!r) {
            return -1;
        }
        @synchronized(context_lock(r)) {
            if (begin == !!r->residentPins) {
                return -1;
            }
            if (begin) {
                if (r.job) {
                    return -1;
                }
                /* Device creation, migration and graphics decoding can use
                 * different serialized frontend threads. A command owns the
                 * callback thread until its async operation has completed. */
                r->residentThread = thread;
                r->residentPins = [NSMutableSet set];
            } else {
                id<MTLCommandBuffer> pending =
                    r->encoding.command ?: r->pending.lastObject.command;
                for (MetalResident *entry in r->residentPins) {
                    entry.command = pending;
                }
                r->residentPins = nil;
            }
            return 0;
        }
    }
}

static void touch(void *opaque, uint32_t sid)
{
    @autoreleasepool {
        MetalContext *r = (__bridge MetalContext *)opaque;
        if (!r) {
            return;
        }
        if (r->drawScope) {
            atomic_store(&r->drawTouched[touch_slot(sid)], r->drawEpoch);
            r->drawTouches[r->drawTouchCount++] = sid;
            if (r->drawTouchCount == DRAW_TOUCHES) {
                draw_touches_flush(r);
            }
            return;
        }
        @synchronized(context_lock(r)) {
            apply_touch(r, sid);
        }
    }
}

static int cpu(void *opaque, uint64_t oldBytes, uint64_t bytes)
{
    @autoreleasepool {
        MetalContext *r = (__bridge MetalContext *)opaque;
        if (!r) {
            return -1;
        }
        @synchronized(context_lock(r)) {
            if (r->cpuReplacing || oldBytes > r->cpuAuthorityBytes) {
                return -1;
            }
            int status = bytes ? reserve_resource(r, oldBytes, bytes) : 0;
            if (!status) {
                r->cpuReplacing = YES;
                r->cpuAuthorityBytes = r->cpuAuthorityBytes - oldBytes + bytes;
                r->cpuOldBytes = oldBytes;
                r->cpuNewBytes = bytes;
            }
            return status;
        }
    }
}

static void cpu_finish(void *opaque, bool commit)
{
    MetalContext *r = (__bridge MetalContext *)opaque;
    if (r) {
        @synchronized(context_lock(r)) {
            if (r->cpuReplacing) {
                if (!commit) {
                    r->cpuAuthorityBytes =
                        r->cpuAuthorityBytes - r->cpuNewBytes + r->cpuOldBytes;
                }
                r->cpuOldBytes = r->cpuNewBytes = 0;
                r->cpuReplacing = NO;
            }
        }
    }
}

static void pin(void *opaque, uint32_t sid, bool pinned)
{
    MetalContext *r = (__bridge MetalContext *)opaque;
    if (r) {
        /* Only the serialized frontend adds/removes residency entries. A
         * display MMIO write must not acquire a draw worker's monitor. */
        MetalResident *entry = r->resident[@(sid)];
        if (entry) {
            atomic_store_explicit(&entry->displayPinned, pinned,
                                  memory_order_release);
        }
    }
}

static void *read_buffer(void *opaque, size_t bytes)
{
    MetalContext *r = (__bridge MetalContext *)opaque;
    return r && bytes <= r->displayPixels.length ? r->displayPixels.mutableBytes
                                                 : NULL;
}

static int display_prepare(void *opaque)
{
    MetalContext *r = (__bridge MetalContext *)opaque;
    if (!r) {
        return -1;
    }
    @autoreleasepool {
        @synchronized(context_lock(r)) {
            if (r->displayPixels) {
                return 0;
            }
            /* Prepare only with a committed display mode. Legacy guests do
             * not pay for the separate, fixed display readback workspace. */
            const size_t bytes = 8 * 1024 * 1024;
            int status = reserve_working(r, 2 * bytes);
            if (status) {
                return status;
            }
            id<MTLCommandQueue> queue = [r->device newCommandQueue];
            id<MTLBuffer> scratch =
                [r->device newBufferWithLength:bytes
                                       options:MTLResourceStorageModeShared];
            NSMutableData *pixels = [NSMutableData dataWithLength:bytes];
            if (!queue || !scratch || !pixels) {
                return -3;
            }
            status = scanout_prepare(r);
            if (status) {
                return status;
            }
            r->displayQueue = queue;
            r->displayScratch = scratch;
            r->displayPixels = pixels;
            return 0;
        }
    }
}

EXPORT const ThufurSVGA3DResidency *thufur_svga3d_residency(void)
{
    static const ThufurSVGA3DResidency api = {sizeof(api),
                                              configure,
                                              update,
                                              remove_entry,
                                              command,
                                              touch,
                                              stream_cached_buffer,
                                              cpu,
                                              cpu_finish,
                                              pin,
                                              scanout_begin,
                                              scanout_wait,
                                              scanout_read,
                                              read_completed,
                                              read_buffer,
                                              display_prepare};
    return &api;
}
