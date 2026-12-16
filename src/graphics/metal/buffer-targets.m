#include "internal.h"
#include "thufur/pixels.h"
#include "clear-source.h"

static id<MTLComputePipelineState> buffer_pipeline(MetalContext *r, BOOL fill)
{
    id<MTLComputePipelineState> pipeline = fill ? r->bufferFill : r->bufferCopy;
    if (!pipeline) {
        NSError *error = nil;
        if (!r->clearLibrary) {
            r->clearLibrary =
                builtin_library(r->device, @(clear_source), "clear");
        }
        pipeline = compute_state(
            r,
            [r->clearLibrary
                newFunctionWithName:fill ? @"buffer_fill" : @"buffer_copy"],
            &error);
        if (fill) {
            r->bufferFill = pipeline;
        } else {
            r->bufferCopy = pipeline;
        }
        if (!pipeline) {
            metal_report(THUFUR_REPORT_ERROR,
                         error.description.UTF8String ?: "allocation failed",
                         "Building the built-in buffer target pipeline failed");
        }
    }
    return pipeline;
}

MetalSurface *buffer_target(MetalContext *r, const ThufurColorTarget *c)
{
    MetalStreamBuffer *buffer = (__bridge MetalStreamBuffer *)c->buffer;
    uint32_t unit = thufur_render_unit(c->view_format);
    MTLPixelFormat format = native_color_format(c->view_format);
    if (!buffer || !unit || format == MTLPixelFormatInvalid || !c->level ||
        c->level > THUFUR_TEXTURE_DIMENSION ||
        ((uint64_t)c->face + c->level) * unit > buffer.storage.length ||
        ![r->device supportsFamily:MTLGPUFamilyApple1] ||
        !buffer_pipeline(r, NO)) {
        return nil;
    }
    MetalSurface *view = buffer.renderView;
    if (view.texture &&
        (view.width != c->level || view.format != c->view_format)) {
        flush_render(r);
        discard_derived(r, view);
    }
    if (!view.texture) {
        NSUInteger alignment =
            [r->device minimumLinearTextureAlignmentForPixelFormat:format];
        NSUInteger row = ((NSUInteger)c->level * unit + alignment - 1) /
                         alignment * alignment;
        if (reserve_working(r, row)) {
            return nil;
        }
        id<MTLBuffer> storage =
            [r->device newBufferWithLength:row
                                   options:MTLResourceStorageModeShared];
        if (!storage || reserve_working(r, storage.allocatedSize)) {
            return nil;
        }
        MTLTextureDescriptor *d =
            [MTLTextureDescriptor texture2DDescriptorWithPixelFormat:format
                                                               width:c->level
                                                              height:1
                                                           mipmapped:NO];
        d.storageMode = MTLStorageModeShared;
        d.usage = MTLTextureUsageRenderTarget | MTLTextureUsageShaderRead;
        id<MTLTexture> texture = [storage newTextureWithDescriptor:d
                                                            offset:0
                                                       bytesPerRow:row];
        if (!texture) {
            return nil;
        }
        view = [MetalSurface new];
        view.width = c->level;
        view.height = view.volume = 1;
        view.format = c->view_format;
        view.texture = texture;
        view.renderStorage = storage;
        view.bufferCopy =
            add_derived(r, view, 3, texture, storage.allocatedSize);
        buffer.renderView = view;
    }
    touch_derived(r, view.bufferCopy, nil);
    return view;
}

int buffer_targets_transfer(MetalContext *r, const ThufurColorTarget *colors,
                            const MetalTargets *targets, BOOL upload)
{
    BOOL present = NO;
    for (unsigned i = 0; i < THUFUR_COLOR_TARGETS; i++) {
        present |= colors[i].buffer != NULL;
    }
    if (!present) {
        return 0;
    }
    id<MTLComputePipelineState> pipeline = buffer_pipeline(r, NO);
    id<MTLCommandBuffer> command = operation_command(r);
    id<MTLComputeCommandEncoder> compute = [command computeCommandEncoder];
    profile_name(compute, "buffer-targets");
    if (!pipeline || !compute) {
        return -4;
    }
    [compute setComputePipelineState:pipeline];
    for (unsigned i = 0; i < THUFUR_COLOR_TARGETS; i++) {
        const ThufurColorTarget *c = &colors[i];
        if (!c->buffer) {
            continue;
        }
        MetalStreamBuffer *buffer = (__bridge MetalStreamBuffer *)c->buffer;
        MetalSurface *view = targets->views[i];
        uint32_t unit = thufur_render_unit(c->view_format);
        uint32_t offsets[2] = {upload ? c->face * unit : 0,
                               upload ? 0 : c->face * unit};
        [compute setBuffer:upload ? buffer.storage : view.renderStorage
                    offset:0
                   atIndex:0];
        [compute setBuffer:upload ? view.renderStorage : buffer.storage
                    offset:0
                   atIndex:1];
        [compute setBytes:offsets length:sizeof(offsets) atIndex:2];
        [compute dispatchThreads:MTLSizeMake((NSUInteger)c->level * unit, 1, 1)
            threadsPerThreadgroup:MTLSizeMake(pipeline.threadExecutionWidth, 1,
                                              1)];
        touch_derived(r, view.bufferCopy, command);
    }
    [compute endEncoding];
    return submit_batched(r, command);
}

int buffer_clear(void *opaque, void *handle, uint32_t first, uint32_t count,
                 const void *pixel, uint32_t unit,
                 const ThufurClearRect *rectangles, uint32_t rectangle_count)
{
    MetalContext *r = (__bridge MetalContext *)opaque;
    MetalStreamBuffer *buffer = (__bridge MetalStreamBuffer *)handle;
    if (!r || !buffer || !pixel || !unit || unit > 16 || !count ||
        ((uint64_t)first + count) * unit > buffer.storage.length ||
        rectangle_count > 256 || (rectangle_count && !rectangles)) {
        return -1;
    }
    ThufurClearRect whole = {0, 0, count, 1};
    const ThufurClearRect *rects = rectangle_count ? rectangles : &whole;
    uint32_t n = rectangle_count ?: 1;
    for (uint32_t i = 0; i < n; i++) {
        if (rects[i].y || rects[i].height != 1 || !rects[i].width ||
            (uint64_t)rects[i].x + rects[i].width > count) {
            return -1;
        }
    }
    @autoreleasepool {
        @synchronized(context_lock(r)) {
            id<MTLComputePipelineState> pipeline = buffer_pipeline(r, YES);
            id<MTLCommandBuffer> command = operation_command(r);
            id<MTLComputeCommandEncoder> compute =
                [command computeCommandEncoder];
            profile_name(compute, "buffer-targets");
            if (!pipeline || !compute) {
                return -4;
            }
            [compute setComputePipelineState:pipeline];
            [compute setBuffer:buffer.storage offset:0 atIndex:0];
            [compute setBytes:pixel length:unit atIndex:1];
            for (uint32_t i = 0; i < n; i++) {
                uint32_t range[2] = {(first + rects[i].x) * unit, unit};
                [compute setBytes:range length:sizeof(range) atIndex:2];
                [compute dispatchThreads:MTLSizeMake(
                                             (NSUInteger)rects[i].width * unit,
                                             1, 1)
                    threadsPerThreadgroup:MTLSizeMake(
                                              pipeline.threadExecutionWidth, 1,
                                              1)];
            }
            [compute endEncoding];
            return submit_batched(r, command);
        }
    }
}
