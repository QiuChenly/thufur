#include "internal.h"
#include "thufur/guest.h"
#include "thufur/pixels.h"

static int copy_planes(MetalContext *r, MetalSurface *src,
                       uint32_t source_layer, MetalSurface *dst,
                       uint32_t target_layer)
{
    BOOL fromDepth = src.depthTexture != nil;
    MetalSurface *depth = fromDepth ? src : dst;
    if (depth.format != 8 && depth.format != 76) {
        return -1;
    }
    if (r->failed || multisample_library(r)) {
        return -4;
    }
    MetalSurface *color =
        fromDepth ? render_surface(dst, target_layer, 0, dst.format, 0)
                  : render_surface(src, source_layer, 0, src.format, 0);
    depth = depth_view(depth, fromDepth ? source_layer : target_layer, 0, 0);
    id<MTLTexture> bits = multisample_color(color);
    if (!depth.depthTexture || !bits) {
        return -3;
    }
    NSNumber *key = @(depth.format | src.samples << 8 | fromDepth << 16);
    id<MTLRenderPipelineState> pipeline = r->multisamplePlaneCopies[key];
    if (!pipeline) {
        MTLRenderPipelineDescriptor *d = [MTLRenderPipelineDescriptor new];
        d.vertexFunction =
            [r->multisampleLibrary newFunctionWithName:@"multisample_vertex"];
        d.fragmentFunction = [r->multisampleLibrary
            newFunctionWithName:fromDepth ? @"multisample_plane_color"
                                          : @"multisample_plane_depth"];
        d.colorAttachments[0].pixelFormat =
            fromDepth ? bits.pixelFormat : MTLPixelFormatInvalid;
        d.depthAttachmentPixelFormat =
            fromDepth ? MTLPixelFormatInvalid : depth.depthTexture.pixelFormat;
        d.rasterSampleCount = src.samples;
        NSError *error = nil;
        pipeline = render_pipeline(r, d, &error);
        if (!pipeline) {
            return -4;
        }
        r->multisamplePlaneCopies[key] = pipeline;
    }
    MTLRenderPassDescriptor *pass =
        [MTLRenderPassDescriptor renderPassDescriptor];
    multisample_positions(r, pass, src.samples, YES);
    pass.colorAttachments[0].texture = fromDepth ? bits : nil;
    pass.colorAttachments[0].loadAction = MTLLoadActionDontCare;
    pass.colorAttachments[0].storeAction = MTLStoreActionStore;
    pass.depthAttachment.texture = fromDepth ? nil : depth.depthTexture;
    pass.depthAttachment.loadAction = MTLLoadActionDontCare;
    pass.depthAttachment.storeAction = MTLStoreActionStore;
    id<MTLDepthStencilState> state = nil;
    if (!fromDepth) {
        ThufurDepthStencilState d = {
            .depth_enable = 1, .depth_write = 1, .depth_func = 8};
        state = depth_state(r, &d);
        if (!state) {
            return -3;
        }
    }
    id<MTLCommandBuffer> command = operation_command(r);
    id<MTLRenderCommandEncoder> encoder =
        [command renderCommandEncoderWithDescriptor:pass];
    if (!encoder) {
        return -4;
    }
    [encoder setRenderPipelineState:pipeline];
    [encoder setFragmentTexture:fromDepth ? depth.depthTexture : bits
                        atIndex:0];
    uint32_t format = depth.format;
    [encoder setFragmentBytes:&format length:sizeof(format) atIndex:0];
    if (state) {
        [encoder setDepthStencilState:state];
    }
    [encoder drawPrimitives:MTLPrimitiveTypeTriangle
                vertexStart:0
                vertexCount:3];
    [encoder endEncoding];
    int result = submit_batched(r, command);
    if (!result) {
        discard_derived(r, dst);
    }
    return result;
}

int multisample_copy(void *opaque, uint32_t source, uint32_t source_layer,
                     uint32_t target, uint32_t target_layer)
{
    MetalContext *r = (__bridge MetalContext *)opaque;
    if (!r || source >= IMAGE_IDS || target >= IMAGE_IDS ||
        (source == target && source_layer == target_layer)) {
        return -1;
    }
    @autoreleasepool {
        @synchronized(context_lock(r)) {
            MetalSurface *src = surface_at(r, source),
                         *dst = surface_at(r, target);
            if (!src || !dst || src.samples <= 1 ||
                src.samples != dst.samples || src.width != dst.width ||
                src.height != dst.height || source_layer >= src.volume ||
                target_layer >= dst.volume ||
                (src.format != dst.format &&
                 !thufur_surface_copy_compatible(src.format, dst.format)) ||
                !!src.stencilTexture != !!dst.stencilTexture) {
                return -1;
            }
            if (!!src.depthTexture != !!dst.depthTexture) {
                return copy_planes(r, src, source_layer, dst, target_layer);
            }
            id<MTLTexture> from = src.depthTexture ?: multisample_color(src);
            id<MTLTexture> to = dst.depthTexture ?: multisample_color(dst);
            if (!from || !to || from.pixelFormat != to.pixelFormat) {
                return -1;
            }
            if (r->failed) {
                return -4;
            }
            id<MTLCommandBuffer> command = operation_command(r);
            id<MTLBlitCommandEncoder> copy = [command blitCommandEncoder];
            if (!copy) {
                return -4;
            }
            for (unsigned plane = 0; plane < (src.stencilTexture ? 2u : 1u);
                 plane++) {
                [copy copyFromTexture:plane ? src.stencilTexture : from
                          sourceSlice:source_layer
                          sourceLevel:0
                            toTexture:plane ? dst.stencilTexture : to
                     destinationSlice:target_layer
                     destinationLevel:0
                           sliceCount:1
                           levelCount:1];
            }
            [copy endEncoding];
            int result = submit_batched(r, command);
            if (!result) {
                if (src.depth.length) {
                    size_t span =
                        (size_t)src.width * src.height * src.samples * 4;
                    memcpy(
                        (uint8_t *)dst.depth.mutableBytes + target_layer * span,
                        (const uint8_t *)src.depth.bytes + source_layer * span,
                        span);
                }
                discard_derived(r, dst);
            }
            return result;
        }
    }
}

int multisample_resolve(void *opaque, uint32_t source, uint32_t source_layer,
                        uint32_t target, uint32_t target_layer,
                        uint32_t target_level, uint32_t format)
{
    MetalContext *r = (__bridge MetalContext *)opaque;
    uint32_t storage = thufur_surface_storage_format(format);
    if (!r || source >= IMAGE_IDS || target >= IMAGE_IDS || !format ||
        thufur_surface_typeless(format) || !thufur_render_unit(storage) ||
        thufur_texel_type(storage)) {
        return -1;
    }
    @autoreleasepool {
        @synchronized(context_lock(r)) {
            MetalSurface *owner = surface_at(r, target);
            MetalSurface *src = render_surface(surface_at(r, source),
                                               source_layer, 0, storage, 0);
            MetalSurface *dst =
                render_surface(owner, target_layer, target_level, storage, 0);
            if (!src || !dst || owner.kind == THUFUR_TEXTURE_3D ||
                src.samples <= 1 || dst.samples > 1 || src.width != dst.width ||
                src.height != dst.height) {
                return -1;
            }
            if (r->failed) {
                return -4;
            }
            id<MTLTexture> from = src.texture, to = dst.texture;
            if (format == 69 || format == 115 || format == 117) {
                MTLPixelFormat srgb = storage == 68
                                          ? MTLPixelFormatRGBA8Unorm_sRGB
                                          : MTLPixelFormatBGRA8Unorm_sRGB;
                from = [from newTextureViewWithPixelFormat:srgb];
                to = [to newTextureViewWithPixelFormat:srgb];
                if (!from || !to) {
                    return -3;
                }
            }
            MTLRenderPassDescriptor *pass =
                [MTLRenderPassDescriptor renderPassDescriptor];
            pass.colorAttachments[0].texture = from;
            pass.colorAttachments[0].resolveTexture = to;
            pass.colorAttachments[0].loadAction = MTLLoadActionLoad;
            pass.colorAttachments[0].storeAction =
                MTLStoreActionStoreAndMultisampleResolve;
            id<MTLCommandBuffer> command = operation_command(r);
            id<MTLRenderCommandEncoder> encoder =
                [command renderCommandEncoderWithDescriptor:pass];
            if (!encoder) {
                return -4;
            }
            [encoder endEncoding];
            int result = submit_batched(r, command);
            if (!result) {
                discard_derived(r, owner);
            }
            return result;
        }
    }
}
