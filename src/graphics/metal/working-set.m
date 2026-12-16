#include "internal.h"
#import <objc/runtime.h>

@implementation MetalAllocationLedger
- (uint64_t)totalBytes
{
    return atomic_load_explicit(&temporary, memory_order_relaxed) +
           atomic_load_explicit(&authoritative, memory_order_relaxed);
}
- (uint64_t)authorityBytes
{
    return atomic_load_explicit(&authoritative, memory_order_relaxed);
}
@end

@implementation MetalAllocation
- (instancetype)initWithStorage:(id)storage
                          bytes:(uint64_t)bytes
                  authoritative:(BOOL)authoritative
                         ledger:(MetalAllocationLedger *)ledger
{
    self = [super init];
    if (self) {
        _storage = storage;
        _bytes = bytes;
        _authoritative = authoritative;
        _ledger = ledger;
        atomic_fetch_add_explicit(authoritative ? &ledger->authoritative
                                                : &ledger->temporary,
                                  bytes, memory_order_relaxed);
        /* Storage owns its charge. The ledger stays live after context reset
         * or destruction, including releases from GPU completion threads. */
        objc_setAssociatedObject(storage, (__bridge void *)ledger, self,
                                 OBJC_ASSOCIATION_RETAIN_NONATOMIC);
    }
    return self;
}
- (void)dealloc
{
    atomic_fetch_sub_explicit(_authoritative ? &_ledger->authoritative
                                             : &_ledger->temporary,
                              _bytes, memory_order_relaxed);
}
@end

BOOL derived_pinned(MetalContext *r, MetalDerived *entry)
{
    if (!entry) {
        return NO;
    }
    MTLCommandBufferStatus status = entry.command.status;
    return (r->workingDraw && entry.pinnedDraw == r->workingDraw) ||
           (entry.command && status != MTLCommandBufferStatusCompleted &&
            status != MTLCommandBufferStatusError);
}

/* Allocation charges follow actual storage lifetime without walking every
 * live resource for each tiny draw parameter or argument table. */
static uint64_t allocations(MetalContext *r, uint64_t *authoritative)
{
    uint64_t authority = r->allocationLedger.authorityBytes;
    if (authoritative) {
        *authoritative = authority;
    }
    return authority + atomic_load_explicit(&r->allocationLedger->temporary,
                                            memory_order_relaxed);
}

uint64_t resource_bytes(MetalContext *r)
{
    uint64_t authoritative;
    allocations(r, &authoritative);
    return r->bytes - resident_bytes(r, NO) + r->cpuAuthorityBytes +
           authoritative;
}

static void evict(MetalContext *r, MetalDerived *entry)
{
    dx_invalidate_tables(r);
    MetalSurface *s = entry.owner;
    if (entry.kind == 0) {
        s.sampledDepth = nil;
        s.sampledCube = nil;
        s.depthCopy = nil;
    } else if (entry.kind == 1) {
        s.srgbTexture = nil;
        s.srgbCopy = nil;
    } else if (entry.kind == 2) {
        s.borderMask = nil;
        s.borderCopy = nil;
    } else {
        s.texture = nil;
        s.renderStorage = nil;
        s.bufferCopy = nil;
    }
    s.samplingView = nil;
    r->derivedBytes -= entry.bytes;
    [r->derived removeObjectIdenticalTo:entry];
    if (r->profile) {
        fprintf(
            stderr,
            "thufur_metal working_evict kind=%u bytes=%llu remaining=%llu\n",
            entry.kind, entry.bytes, r->derivedBytes);
    }
}

void discard_derived(MetalContext *r, MetalSurface *surface)
{
    MetalDerived *copies[] = {surface.depthCopy, surface.srgbCopy,
                              surface.borderCopy, surface.bufferCopy};
    for (unsigned i = 0; i < sizeof(copies) / sizeof(*copies); i++) {
        MetalDerived *entry = copies[i];
        if (entry) {
            if (derived_pinned(r, entry)) {
                retire_resource(r, entry.bytes, r->pending.lastObject);
            }
            evict(r, entry);
        }
    }
}

static uint64_t occupied(MetalContext *r, int64_t authorityOffset)
{
    /* Native residency is already included in logical resource bytes. */
    return (uint64_t)((int64_t)(r->bytes + r->cpuAuthorityBytes +
                                r->retiredBytes + allocations(r, NULL)) +
                      authorityOffset) +
           r->derivedBytes + resident_bytes(r, YES) + r->cpuOldBytes +
           r->displayScratch.allocatedSize + r->displayPixels.length;
}

/* The two vertex buffers first: they grow on their own and are not reviewed. */
enum { SCRATCH_REVIEWED = 2, SCRATCH_SLOTS = 3 + 4 + METAL_EXPANSION_BUFFERS };

static void scratch_slots(MetalContext *r,
                          __strong id<MTLBuffer> *slots[SCRATCH_SLOTS])
{
    unsigned count = 0;
    slots[count++] = &r->geometryPositions;
    slots[count++] = &r->geometryOutputs;
    slots[count++] = &r->tessellationScratch;
    for (unsigned i = 0; i < 4; i++) {
        slots[count++] = &r->tessellationBuffers[i];
    }
    for (unsigned i = 0; i < METAL_EXPANSION_BUFFERS; i++) {
        slots[count++] = &r->expansionScratch[i];
    }
}

/* Scratch costs a later draw one allocation, and anything else costs it a
 * rebuild, so scratch goes first. The running draw keeps what it tracked. */
static void drop_idle_scratch(MetalContext *r)
{
    __strong id<MTLBuffer> *slots[SCRATCH_SLOTS];
    scratch_slots(r, slots);
    for (unsigned i = 0; i < SCRATCH_SLOTS; i++) {
        MetalAllocation *entry =
            *slots[i] ? objc_getAssociatedObject(
                            *slots[i], (__bridge void *)r->allocationLedger)
                      : nil;
        if (!r->workingScope || entry.workingScope != r->workingScope) {
            *slots[i] = nil;
        }
    }
}

/* Scratch keeps its size only while recent draws need at least half of it, so
 * routine draws never reallocate and storage a one-off draw grew goes back. A
 * fixed bound would instead reallocate on every draw of any game above it. */
void trim_scratch(MetalContext *r)
{
    if (r->workingSerial < r->scratchReview) {
        return;
    }
    r->scratchReview = r->workingSerial + METAL_SCRATCH_REVIEW;
    __strong id<MTLBuffer> *slots[SCRATCH_SLOTS];
    scratch_slots(r, slots);
    uint64_t kept = 0, dropped = 0;
    for (unsigned i = SCRATCH_REVIEWED; i < SCRATCH_SLOTS; i++) {
        id<MTLBuffer> buffer = *slots[i];
        MetalAllocation *entry =
            buffer ? objc_getAssociatedObject(
                         buffer, (__bridge void *)r->allocationLedger)
                   : nil;
        if (buffer.length / 2 > entry.peak) {
            dropped += buffer.allocatedSize;
            *slots[i] = nil;
        } else {
            kept += buffer.allocatedSize;
            entry.peak = 0;
        }
    }
    if (r->profile && dropped) {
        fprintf(stderr, "thufur_metal scratch kept=%llu dropped=%llu\n", kept,
                dropped);
    }
}

static int reclaim(MetalContext *r, int64_t authorityOffset, uint64_t limit)
{
    if (occupied(r, authorityOffset) > limit) {
        drop_idle_scratch(r);
    }
    while (occupied(r, authorityOffset) > limit) {
        MetalDerived *oldest = nil;
        for (MetalDerived *entry in r->derived) {
            if (!derived_pinned(r, entry) &&
                (!oldest || entry.lastUse < oldest.lastUse)) {
                oldest = entry;
            }
        }
        MetalResident *cached = resident_oldest(r);
        if (cached && (!oldest || cached.lastUse < oldest.lastUse)) {
            uint64_t retired = r->retiredBytes;
            int result = resident_evict(r, cached);
            if (result > 0) {
                continue;
            }
            if (result) {
                return result;
            }
            /* A released cache can still be held by encoded work. Retire it
             * before discarding another cache merely to cover that lifetime. */
            if (r->retiredBytes > retired) {
                return occupied(r, authorityOffset) > limit ? -2 : 0;
            }
        } else if (oldest) {
            evict(r, oldest);
        } else {
            return -2;
        }
    }
    return 0;
}

static int reserve_pool(MetalContext *r, int64_t adjustment, uint64_t bytes)
{
    uint64_t budget = r->budget - MIN(r->budget, r->segmentBytes);
    uint64_t pool = budget + thufur_working_set_bytes();
    for (unsigned attempt = 0; attempt < 2; attempt++) {
        if (bytes <= pool) {
            int result = reclaim(r, adjustment, pool - bytes);
            if (result != -2) {
                return result;
            }
        }
        if (attempt) {
            break;
        }
        dx_invalidate_tables(r);
        [r->stagingPool removeAllObjects];
        r->stagingPoolBytes = 0;
        if (drain(r)) {
            return -4;
        }
        /* Reusable scratch is expendable after retirement. Completed readback
         * pixels stay valid until their caller starts another operation. */
        drop_scratch(r);
    }
    fprintf(
        stderr,
        "thufur_metal working_rejected requested=%llu authoritative=%llu pool=%llu\n",
        bytes,
        (uint64_t)((int64_t)(resource_bytes(r) + r->retiredBytes) + adjustment),
        pool);
    return -2;
}

int reserve_working(MetalContext *r, uint64_t bytes)
{
    return reserve_pool(r, 0, bytes);
}

int reserve_authority_pool(MetalContext *r, uint64_t oldBytes, uint64_t bytes)
{
    /* The old storage remains live until its successor is committed. */
    return reserve_pool(r, (int64_t)bytes - (int64_t)oldBytes, oldBytes);
}

int reserve_transient(MetalContext *r, uint64_t bytes)
{
    if (bytes > thufur_transient_bytes()) {
        char detail[64];
        snprintf(detail, sizeof(detail), "%llu bytes, limit %llu", bytes,
                 thufur_transient_bytes());
        metal_report(THUFUR_REPORT_ERROR, detail,
                     "A transient allocation exceeds its limit");
        return -2;
    }
    uint64_t current = r->workingBytes;
    return reserve_working(r, bytes > current ? bytes - current : 0);
}

static void count_working(MetalContext *r, MetalAllocation *entry)
{
    if (r->workingScope) {
        entry.workingScope = r->workingScope;
        r->workingBytes += entry.bytes;
    }
}

static int track(MetalContext *r, id storage, uint64_t bytes,
                 BOOL authoritative)
{
    if (!storage) {
        return -3;
    }
    MetalAllocation *existing =
        objc_getAssociatedObject(storage, (__bridge void *)r->allocationLedger);
    if (r->workingScope && existing.workingScope == r->workingScope) {
        return 0;
    }
    uint64_t current = r->workingBytes;
    if (!authoritative && r->workingScope &&
        (bytes > thufur_transient_bytes() ||
         current > thufur_transient_bytes() - bytes)) {
        char detail[64];
        snprintf(detail, sizeof(detail), "%llu bytes, limit %llu",
                 current + bytes, thufur_transient_bytes());
        metal_report(THUFUR_REPORT_ERROR, detail,
                     "A transient allocation exceeds its limit");
        return -2;
    }
    if (existing) {
        if (!authoritative) {
            count_working(r, existing);
        }
        return 0;
    }
    int status = authoritative ? reserve_resource(r, 0, bytes)
                               : reserve_working(r, bytes);
    if (status) {
        return status;
    }
    MetalAllocation *entry =
        [[MetalAllocation alloc] initWithStorage:storage
                                           bytes:bytes
                                   authoritative:authoritative
                                          ledger:r->allocationLedger];
    if (!authoritative) {
        count_working(r, entry);
    }
    return 0;
}

int track_working(MetalContext *r, id storage, uint64_t bytes)
{
    return track(r, storage, bytes, NO);
}

int track_query(MetalContext *r, id<MTLBuffer> buffer)
{
    return track(r, buffer, buffer.allocatedSize, YES);
}

id<MTLBuffer> working_buffer(MetalContext *r, size_t bytes,
                             MTLResourceOptions options)
{
    if (!bytes || bytes > thufur_transient_bytes() ||
        reserve_working(r, bytes)) {
        return nil;
    }
    id<MTLBuffer> buffer = [r->device newBufferWithLength:bytes
                                                  options:options];
    return track_working(r, buffer, buffer.allocatedSize) ? nil : buffer;
}

/* GPU-only storage kept between draws. Queue order and hazard tracking separate
 * its users, so reuse needs no CPU wait. */
id<MTLBuffer> working_scratch(MetalContext *r, __strong id<MTLBuffer> *slot,
                              size_t bytes)
{
    id<MTLBuffer> buffer = *slot;
    if (buffer.length < bytes ||
        r->workingBytes + buffer.allocatedSize > thufur_transient_bytes()) {
        buffer = *slot = nil;
    }
    if (buffer) {
        if (track_working(r, buffer, buffer.allocatedSize)) {
            return nil;
        }
    } else {
        buffer = working_buffer(r, bytes, MTLResourceStorageModePrivate);
        *slot = buffer;
    }
    MetalAllocation *entry =
        objc_getAssociatedObject(buffer, (__bridge void *)r->allocationLedger);
    entry.peak = MAX(entry.peak, bytes);
    return buffer;
}

void drop_scratch(MetalContext *r)
{
    r->geometryPositions = r->geometryOutputs = r->tessellationScratch =
        r->streamSpan = nil;
    for (unsigned i = 0; i < METAL_EXPANSION_BUFFERS; i++) {
        r->expansionScratch[i] = nil;
    }
    for (unsigned i = 0; i < 4; i++) {
        r->tessellationBuffers[i] = nil;
    }
}

id<MTLBuffer> working_input(MetalContext *r, const void *input, size_t bytes,
                            MTLResourceOptions options)
{
    id<MTLBuffer> buffer = working_buffer(r, bytes, options);
    if (buffer) {
        memcpy(buffer.contents, input, bytes);
    }
    return buffer;
}

NSMutableData *working_data(MetalContext *r, size_t bytes)
{
    if (bytes > thufur_transient_bytes() || reserve_working(r, bytes)) {
        return nil;
    }
    NSMutableData *data = [NSMutableData dataWithLength:bytes];
    return track_working(r, data, bytes) ? nil : data;
}

void touch_derived(MetalContext *r, MetalDerived *entry,
                   id<MTLCommandBuffer> command)
{
    if (!entry) {
        return;
    }
    entry.lastUse = ++r->workingClock;
    if (command) {
        entry.command = command;
    }
    if (r->workingDraw && entry.pinnedDraw != r->workingDraw) {
        entry.pinnedDraw = r->workingDraw;
        [r->workingPins addObject:entry];
    }
}

void working_end(MetalContext *r, id<MTLCommandBuffer> command)
{
    if (command) {
        for (MetalDerived *entry in r->workingPins) {
            entry.command = command;
        }
    }
    [r->workingPins removeAllObjects];
    r->workingDraw = r->workingScope = r->workingBytes = 0;
}

MetalDerived *add_derived(MetalContext *r, MetalSurface *s, unsigned kind,
                          id<MTLTexture> texture, uint64_t bytes)
{
    MetalDerived *entry = [MetalDerived new];
    entry.owner = s;
    entry.kind = kind;
    entry.texture = texture;
    entry.bytes = bytes;
    r->derivedBytes += bytes;
    [r->derived addObject:entry];
    touch_derived(r, entry, nil);
    return entry;
}
