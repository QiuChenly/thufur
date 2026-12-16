#include "draw-internal.h"
#include "thufur/pixels.h"
#include "thufur/guest.h"

typedef struct MetalMemoryView {
    uint32_t elements, words, stride, kind, first, format;
} MetalMemoryView;
_Static_assert(sizeof(MetalMemoryView) == 24, "MSL memory view layout");

@implementation MetalStorageBindings
@end

int sm5_graphics_plan(void *opaque, uint32_t stage, uint32_t slot,
                      ThufurSM5GraphicsPlan *out)
{
    MetalContext *r = (__bridge MetalContext *)opaque;
    if (!r || stage >= 3 || slot >= SHADER_SLOTS || !out) {
        return -1;
    }
    MetalShader *shader = r->shaders[stage][slot];
    if (!shader) {
        return -1;
    }
    ThufurSM5GraphicsPlan plan = {.count = shader->storageCount};
    memcpy(plan.bindings, shader->storage, sizeof(plan.bindings));
    *out = plan;
    return 0;
}

int sm5_storage_bindings(MetalShader *shader, const ThufurSM5Memory *memory,
                         uint32_t count, MetalStorageBindings **out)
{
    if (!shader || count != shader->storageCount ||
        count > THUFUR_STORAGE_BINDINGS || (count && !memory) || !out) {
        return -1;
    }
    NSMutableArray *buffers = [NSMutableArray array];
    for (unsigned i = 0; i < count; i++) {
        if (shader->storage[i].index >= THUFUR_STORAGE_BINDINGS) {
            return -1;
        }
        if (memory[i].buffer) {
            [buffers addObject:(__bridge id)memory[i].buffer];
        }
    }
    MetalStorageBindings *bindings = [MetalStorageBindings new];
    bindings.shader = shader;
    bindings.views = [NSData dataWithBytes:memory
                                    length:count * sizeof(*memory)];
    bindings.buffers = buffers;
    *out = bindings;
    return 0;
}

int sm5_graphics_bindings(void *opaque, uint32_t stage, uint32_t slot,
                          const ThufurSM5Memory *memory, uint32_t count,
                          void **out)
{
    @autoreleasepool {
        MetalContext *r = (__bridge MetalContext *)opaque;
        if (!r || stage >= 3 || slot >= SHADER_SLOTS || !out || !count ||
            count > THUFUR_STORAGE_BINDINGS || !memory) {
            return -1;
        }
        MetalShader *shader = r->shaders[stage][slot];
        if (!shader || count != shader->storageCount) {
            return -1;
        }
        MetalStorageBindings *bindings = nil;
        int result = sm5_storage_bindings(shader, memory, count, &bindings);
        if (result) {
            return result;
        }
        *out = (__bridge_retained void *)bindings;
        return 0;
    }
}

void sm5_graphics_release(void *handle)
{
    CFBridgingRelease(handle);
}

int sm5_prepare_graphics(MetalDraw *s)
{
    MetalShader *shaders[] = {s->vs, s->ps, s->gs, s->hull, s->domain};
    for (unsigned stage = 0; stage < 5; stage++) {
        MetalShader *shader = shaders[stage];
        if (!shader || !shader->storageCount) {
            continue;
        }
        MetalStorageBindings *bindings =
            stage < 3
                ? (__bridge MetalStorageBindings *)s->expansion->storage[stage]
                : ((__bridge MetalTessellationBindings *)
                       s->expansion->tessellation[stage - 3])
                      .memory;
        if (bindings.shader != shader ||
            bindings.views.length !=
                shader->storageCount * sizeof(ThufurSM5Memory)) {
            return -1;
        }
        NSMapTable<id<MTLResource>, NSNumber *> *usage =
            [NSMapTable strongToStrongObjectsMapTable];
        id<MTLBuffer> buffer = nil;
        NSUInteger bufferOffset = 0;
        int result = sm5_memory_table(s->r, shader, bindings.views.bytes,
                                      &buffer, &bufferOffset, usage);
        if (result) {
            return result;
        }
        MetalDXTable *table = [MetalDXTable new];
        table.buffer = buffer;
        table.bufferOffset = bufferOffset;
        NSMutableArray *reads = [NSMutableArray array],
                       *writes = [NSMutableArray array];
        for (id<MTLResource> resource in usage) {
            if ([[usage objectForKey:resource] unsignedIntValue] &
                MTLResourceUsageWrite) {
                [writes addObject:resource];
            } else {
                [reads addObject:resource];
            }
        }
        table.resources = reads;
        table.writes = writes;
        NSMutableData *accesses = [NSMutableData data];
        const ThufurSM5Memory *views = bindings.views.bytes;
        for (unsigned i = 0; i < shader->storageCount; i++) {
            MetalStreamBuffer *resource =
                (__bridge MetalStreamBuffer *)views[i].buffer;
            if (!resource) {
                continue;
            }
            MetalShaderAccess access = {
                .resource = resource.storage,
                .first = views[i].offset,
                .count = views[i].bytes,
                .layers = 1,
                .write = thufur_storage_writable(shader->storage[i].index)};
            [accesses appendBytes:&access length:sizeof(access)];
            if (shader->storage[i].counter) {
                access = (MetalShaderAccess){.resource =
                                                 (__bridge id)views[i].counter,
                                             .count = 4,
                                             .layers = 1,
                                             .write = YES};
                [accesses appendBytes:&access length:sizeof(access)];
            }
        }
        table.accesses = accesses;
        s->memoryTables[stage] = table;
    }
    return 0;
}

/* Tables are small and every draw takes one, so they share an allocation that
 * is never rewound: queued work keeps a full one alive until it completes. */
id<MTLBuffer> table_space(MetalContext *r, size_t bytes, NSUInteger *offset)
{
    const size_t arena = 1 << 20;
    size_t size = (bytes + 255) & ~(size_t)255;
    if (!r->tableArena || r->tableCursor + size > r->tableArena.length) {
        r->tableArena =
            working_buffer(r, MAX(arena, size), MTLResourceStorageModeShared);
        r->tableCursor = 0;
    }
    *offset = r->tableCursor;
    r->tableCursor += size;
    return r->tableArena;
}

/* The table is per command: addresses and view ranges cannot change beneath
 * queued work. It retains only small metadata, never a copy of buffer data. */
int sm5_memory_table(MetalContext *r, MetalShader *shader,
                     const ThufurSM5Memory *memory, id<MTLBuffer> *output,
                     NSUInteger *outputOffset,
                     NSMapTable<id<MTLResource>, NSNumber *> *usage)
{
    unsigned handles = 1;
    for (unsigned i = 0; i < shader->storageCount; i++) {
        handles += 1 + !!shader->storage[i].counter +
                   (shader->storage[i].typed && !shader->storage[i].typed_read);
        const ThufurSM5Memory *view = &memory[i];
        MetalStreamBuffer *buffer = (__bridge MetalStreamBuffer *)view->buffer;
        id<MTLBuffer> counter = (__bridge id<MTLBuffer>)view->counter;
        uint32_t unit =
            shader->storage[i].typed
                ? thufur_texel_unit(thufur_surface_storage_format(view->format))
                : 4;
        if ((buffer && shader->storage[i].typed &&
             (!unit ||
              thufur_typed_uav_format(view->format) !=
                  shader->storage[i].typed ||
              (shader->storage[i].typed_read && view->format != 77 &&
               view->format != 78 && view->format != 131) ||
              view->offset % unit ||
              (uint64_t)view->elements * unit != view->bytes)) ||
            (!shader->storage[i].typed && ((view->offset | view->bytes) & 3)) ||
            (buffer &&
             (uint64_t)view->offset + view->bytes > buffer.storage.length) ||
            (!buffer && (view->offset || view->bytes ||
                         (view->elements && view->kind != 3))) ||
            (shader->storage[i].stride &&
             (uint64_t)view->elements * shader->storage[i].stride >
                 view->bytes) ||
            (shader->storage[i].counter && buffer &&
             (!counter || counter.length < 4))) {
            return -1;
        }
    }
    size_t offset = (handles * sizeof(uint64_t) + 15) & ~(size_t)15;
    size_t zero = offset + shader->storageCount * sizeof(MetalMemoryView);
    NSUInteger base = 0;
    id<MTLBuffer> table = table_space(r, zero + 16, &base);
    if (!table) {
        return -3;
    }
    uint8_t *contents = (uint8_t *)table.contents + base;
    memset(contents, 0, zero + 16);
    uint64_t *addresses = (uint64_t *)contents;
    addresses[0] = table.gpuAddress + base + offset;
    MetalMemoryView *params = (void *)(contents + offset);
    unsigned next = 1;
    for (unsigned i = 0; i < shader->storageCount; i++) {
        const ThufurSM5Memory *view = &memory[i];
        MetalStreamBuffer *buffer = (__bridge MetalStreamBuffer *)view->buffer;
        addresses[next++] =
            buffer ? buffer.storage.gpuAddress +
                         (shader->storage[i].typed &&
                                  !shader->storage[i].typed_read &&
                                  view->format != 77 && view->format != 78 &&
                                  view->format != 131
                              ? 0
                              : view->offset)
                   : table.gpuAddress + base + zero;
        params[i].elements = view->elements;
        params[i].words = view->bytes / 4;
        params[i].stride = view->stride;
        params[i].kind = view->kind;
        params[i].format = view->format;
        if (shader->storage[i].typed && !shader->storage[i].typed_read) {
            id<MTLTexture> texture = nil;
            if (buffer) {
                texture = buffer.typedViews[@(view->format)];
                uint32_t unit = thufur_texel_unit(
                    thufur_surface_storage_format(view->format));
                if (!texture) {
                    MTLTextureDescriptor *descriptor = [MTLTextureDescriptor
                        textureBufferDescriptorWithPixelFormat:
                            native_color_format(
                                thufur_surface_storage_format(view->format))
                                                         width:buffer.storage
                                                                   .length /
                                                               unit
                                               resourceOptions:
                                                   buffer.storage
                                                       .resourceOptions
                                                         usage:
                                                             MTLTextureUsageShaderWrite];
                    texture = [buffer.storage
                        newTextureWithDescriptor:descriptor
                                          offset:0
                                     bytesPerRow:(buffer.storage.length /
                                                  unit) *
                                                 unit];
                    if (!texture) {
                        return -3;
                    }
                    if (!buffer.typedViews) {
                        buffer.typedViews = [NSMutableDictionary dictionary];
                    }
                    buffer.typedViews[@(view->format)] = texture;
                }
                params[i].first = view->offset / unit;
                [usage setObject:@(MTLResourceUsageWrite) forKey:texture];
            }
            ((MTLResourceID *)addresses)[next++] = texture.gpuResourceID;
        }
        if (buffer) {
            unsigned flags = MTLResourceUsageRead |
                             (thufur_storage_writable(shader->storage[i].index)
                                  ? MTLResourceUsageWrite
                                  : 0);
            [usage setObject:@([[usage objectForKey:buffer.storage]
                                   unsignedIntValue] |
                               flags)
                      forKey:buffer.storage];
        }
        if (shader->storage[i].counter) {
            id<MTLBuffer> counter = (__bridge id<MTLBuffer>)view->counter;
            addresses[next++] =
                buffer ? counter.gpuAddress : table.gpuAddress + zero;
            if (buffer) {
                [usage setObject:@(MTLResourceUsageRead | MTLResourceUsageWrite)
                          forKey:counter];
            }
        }
    }
    *output = table;
    *outputOffset = base;
    return 0;
}
