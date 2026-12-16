#include "internal.h"
#include "thufur/pixels.h"
#include "blit-source.h"
id<MTLRenderPipelineState> blit_pipeline(MetalContext *r, MTLPixelFormat format)
{
    NSNumber *key = @(format);
    if (!r->blitPipelines[key]) {
        NSError *error = nil;
        if (!r->blitLibrary) {
            r->blitLibrary = builtin_library(r->device, @(blit_source), "blit");
        }
        MTLRenderPipelineDescriptor *d = [MTLRenderPipelineDescriptor new];
        d.vertexFunction = [r->blitLibrary newFunctionWithName:@"blit_vertex"];
        d.fragmentFunction =
            [r->blitLibrary newFunctionWithName:@"blit_fragment"];
        d.colorAttachments[0].pixelFormat = format;
        if (r->blitLibrary) {
            r->blitPipelines[key] = render_pipeline(r, d, &error);
        }
        if (!r->blitPipelines[key]) {
            metal_report(THUFUR_REPORT_ERROR,
                         error.description.UTF8String ?: "allocation failed",
                         "Building the built-in blit pipeline failed");
        }
    }
    return r->blitPipelines[key];
}

static int blit_now(MetalContext *r, const ThufurBlit *b)
{
    @autoreleasepool {
        @synchronized(context_lock(r)) {
            if (r->failed) {
                return -4;
            }
            MetalSurface *src = render_surface(surface_at(r, b->source),
                                               b->source_face, b->source_level,
                                               0, 0),
                         *dst = render_surface(surface_at(r, b->target),
                                               b->target_face, b->target_level,
                                               0, 0);
            if (!src || !dst || thufur_texel_type(src.format) ||
                thufur_texel_type(dst.format)) {
                return -1;
            }
            if (!thufur_blit_rect_valid(b->src, src.width, src.height) ||
                !thufur_blit_rect_valid(b->dst, dst.width, dst.height)) {
                return -1;
            }
            if (src.samples > 1 || dst.samples > 1) {
                if (src.samples <= 1 || dst.samples > 1 ||
                    src.format != dst.format || b->filter || b->src.x ||
                    b->src.y || b->dst.x || b->dst.y ||
                    b->src.width != src.width || b->src.height != src.height ||
                    b->dst.width != dst.width || b->dst.height != dst.height ||
                    src.width != dst.width || src.height != dst.height) {
                    return -1;
                }
                MTLRenderPassDescriptor *pass =
                    [MTLRenderPassDescriptor renderPassDescriptor];
                pass.colorAttachments[0].texture = src.texture;
                pass.colorAttachments[0].depthPlane = src.depthPlane;
                pass.colorAttachments[0].resolveTexture = dst.texture;
                pass.colorAttachments[0].resolveDepthPlane = dst.depthPlane;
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
                return submit_batched(r, command);
            }
            if (!b->filter && b->source != b->target &&
                src.format == dst.format &&
                thufur_mip_native_unit(src.format) &&
                src.texture.textureType != MTLTextureType3D &&
                dst.texture.textureType != MTLTextureType3D &&
                b->src.width == b->dst.width &&
                b->src.height == b->dst.height) {
                id<MTLCommandBuffer> command = operation_command(r);
                id<MTLBlitCommandEncoder> copy = [command blitCommandEncoder];
                if (!copy) {
                    return -4;
                }
                [copy copyFromTexture:src.texture
                          sourceSlice:0
                          sourceLevel:0
                         sourceOrigin:MTLOriginMake(b->src.x, b->src.y, 0)
                           sourceSize:MTLSizeMake(b->src.width, b->src.height,
                                                  1)
                            toTexture:dst.texture
                     destinationSlice:0
                     destinationLevel:0
                    destinationOrigin:MTLOriginMake(b->dst.x, b->dst.y, 0)];
                [copy endEncoding];
                return submit_batched(r, command);
            }
            /* Level views of one surface do not overlap, so a mip chain's
             * blit reads one level while it renders the next. */
            BOOL snapshot =
                (b->source == b->target && b->source_face == b->target_face &&
                 b->source_level == b->target_level) ||
                src.texture.textureType == MTLTextureType3D;
            id<MTLTexture> input;
            if (snapshot) {
                uint64_t bytes = (uint64_t)b->src.width * b->src.height *
                                 thufur_render_unit(src.format);
                int reserved = reserve_transient(r, bytes);
                if (reserved) {
                    return reserved;
                }
                MTLTextureDescriptor *d = [MTLTextureDescriptor
                    texture2DDescriptorWithPixelFormat:src.texture.pixelFormat
                                                 width:b->src.width
                                                height:b->src.height
                                             mipmapped:NO];
                d.storageMode = MTLStorageModePrivate;
                d.usage = MTLTextureUsageShaderRead;
                input = [r->device newTextureWithDescriptor:d];
                reserved = track_working(r, input, input.allocatedSize);
                if (reserved) {
                    return reserved;
                }
            } else {
                input = src.texture;
            }
            if (!input) {
                return -3;
            }
            id<MTLRenderPipelineState> pipeline =
                blit_pipeline(r, dst.texture.pixelFormat);
            if (!pipeline) {
                return -4;
            }
            MTLRenderPassDescriptor *pass =
                [MTLRenderPassDescriptor renderPassDescriptor];
            pass.colorAttachments[0].texture = dst.texture;
            pass.colorAttachments[0].depthPlane = dst.depthPlane;
            pass.colorAttachments[0].loadAction = MTLLoadActionLoad;
            pass.colorAttachments[0].storeAction = MTLStoreActionStore;
            id<MTLCommandBuffer> command =
                snapshot ? ordered_command(r) : operation_command(r);
            if (snapshot) {
                id<MTLBlitCommandEncoder> copy = [command blitCommandEncoder];
                if (!copy) {
                    return -4;
                }
                [copy copyFromTexture:src.texture
                          sourceSlice:0
                          sourceLevel:0
                         sourceOrigin:MTLOriginMake(b->src.x, b->src.y,
                                                    src.depthPlane)
                           sourceSize:MTLSizeMake(b->src.width, b->src.height,
                                                  1)
                            toTexture:input
                     destinationSlice:0
                     destinationLevel:0
                    destinationOrigin:MTLOriginMake(0, 0, 0)];
                [copy endEncoding];
            }
            id<MTLRenderCommandEncoder> encoder =
                [command renderCommandEncoderWithDescriptor:pass];
            if (!encoder) {
                return -4;
            }
            [encoder setRenderPipelineState:pipeline];
            [encoder setViewport:(MTLViewport){b->dst.x, b->dst.y, b->dst.width,
                                               b->dst.height, 0, 1}];
            [encoder
                setScissorRect:(MTLScissorRect){b->dst.x, b->dst.y,
                                                b->dst.width, b->dst.height}];
            float values[12] = {snapshot ? 0 : b->src.x,
                                snapshot ? 0 : b->src.y,
                                b->src.width,
                                b->src.height,
                                b->dst.x,
                                b->dst.y,
                                b->dst.width,
                                b->dst.height,
                                b->filter,
                                dst.format != 1 && dst.format != 4};
            [encoder setFragmentBytes:values length:sizeof(values) atIndex:0];
            [encoder setFragmentTexture:input atIndex:0];
            [encoder drawPrimitives:MTLPrimitiveTypeTriangle
                        vertexStart:0
                        vertexCount:3];
            [encoder endEncoding];
            /* Complete snapshots before another allocation can outlive
             * the image budget; both encoders retain the same queue order. */
            return snapshot ? finish(r, command) : submit_batched(r, command);
        }
    }
}

/* While draws are still encoding on the worker, a blit takes its turn behind
 * them instead of holding the device thread, and every vCPU register access
 * waiting on it, until they are done. It reports at the packet's seal, as
 * they do. */
int surface_blit(void *opaque, const ThufurBlit *b)
{
    MetalContext *r = (__bridge MetalContext *)opaque;
    if (!r || !b || b->source >= IMAGE_IDS || b->target >= IMAGE_IDS ||
        b->filter > 1) {
        return -1;
    }
    if (atomic_load(&r->drawQueued) &&
        pthread_equal(pthread_self(), r->drawThread)) {
        ThufurBlit held = *b;
        if (draw_queue_status(r, ^{
              resident_worker(r, YES);
              int status = blit_now(r, &held);
              resident_worker(r, NO);
              return status;
            })) {
            return 0;
        }
    }
    return blit_now(r, b);
}
