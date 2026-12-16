#include "internal.h"
#include "thufur/svga3d/depth-textures.h"
#include "depth_sampling-source.h"
#include "depth32-source.h"
#include "thufur/pixels.h"

int prepare_depth(MetalContext *r, uint32_t sid, uint32_t compare)
{
    @autoreleasepool {
        if (!r || sid >= IMAGE_IDS || compare > 2) {
            return -1;
        }
        @synchronized(context_lock(r)) {
            MetalSurface *s = surface_at(r, sid);
            if (!s.depthTexture) {
                return -1;
            }
            if (r->failed) {
                return -4;
            }
            if (s.samples > 1) {
                return compare == 2 ? multisample_depth_prepare(r, s) : -1;
            }
            /* A GPU samples its depth buffer in place; reuse the copy until
             * a draw, clear or upload writes the depth again. */
            if (s.depthPrepared && s.sampledDepth &&
                s.depthSamplingMode == compare &&
                s.sampledGeneration == s.depthGeneration) {
                touch_derived(r, s.depthCopy, nil);
                return 0;
            }
            /* Plain depth needs no copy: Metal samples the depth texture
             * itself through a view that places its channels, also while a
             * pass tests against it without writing. Writes still recorded
             * for an open pass end it first, as the copy did. */
            if (s.format != 7 && !s.depthCopy) {
                flush_render(r);
                if (!s.depthPrepared || !s.sampledDepth ||
                    s.depthSamplingMode != compare) {
                    MTLTextureSwizzle rest = compare == 2
                                                 ? MTLTextureSwizzleZero
                                                 : MTLTextureSwizzleRed;
                    id<MTLTexture> depth = s.depthTexture;
                    s.sampledDepth = [depth
                        newTextureViewWithPixelFormat:depth.pixelFormat
                                          textureType:
                                              s.kind == THUFUR_TEXTURE_CUBE
                                                  ? MTLTextureTypeCube
                                                  : depth.textureType
                                               levels:NSMakeRange(
                                                          0,
                                                          depth
                                                              .mipmapLevelCount)
                                               slices:NSMakeRange(
                                                          0, depth.arrayLength)
                                              swizzle:
                                                  MTLTextureSwizzleChannelsMake(
                                                      MTLTextureSwizzleRed,
                                                      rest, rest,
                                                      MTLTextureSwizzleOne)];
                    s.sampledCube = nil;
                    s.samplingView = nil;
                    if (!s.sampledDepth) {
                        return -3;
                    }
                }
                s.depthCompare = compare == 1;
                s.depthPrepared = YES;
                s.depthSamplingMode = compare;
                s.sampledGeneration = s.depthGeneration;
                return 0;
            }
            uint32_t levels = s.depthTexture.mipmapLevelCount;
            uint32_t faces = thufur_texture_layers(s.kind, s.volume);
            uint32_t unit = s.format == 7 ? 8 : 4;
            uint64_t bytes = thufur_texture_size(s.width, s.height, s.volume,
                                                 s.kind, levels, unit);
            if (!s.sampledDepth) {
                int reserved = reserve_working(r, bytes);
                if (reserved) {
                    return reserved;
                }
            }
            if (!r->depthSampling) {
                NSError *error = nil;
                id<MTLLibrary> library = builtin_library(
                    r->device,
                    [NSString
                        stringWithFormat:
                            @"#include <metal_stdlib>\nusing namespace metal;\n%s\n%s",
                            depth32_source, depth_sampling_source],
                    "depth_sampling");
                r->depthSampling = compute_state(
                    r, [library newFunctionWithName:@"depth_samples"], &error);
                if (!r->depthSampling) {
                    metal_report(
                        THUFUR_REPORT_ERROR, error.description.UTF8String,
                        "Building the built-in depth sampling pipeline failed");
                    return -4;
                }
            }
            if (!s.sampledDepth) {
                MTLTextureDescriptor *d = [MTLTextureDescriptor new];
                d.pixelFormat = s.format == 7 ? MTLPixelFormatRG32Float
                                              : MTLPixelFormatR32Float;
                d.textureType =
                    s.kind == THUFUR_TEXTURE_CUBE       ? MTLTextureTypeCube
                    : s.kind == THUFUR_TEXTURE_2D_ARRAY ? MTLTextureType2DArray
                                                        : MTLTextureType2D;
                d.width = s.width;
                d.height = s.height;
                d.arrayLength =
                    s.kind == THUFUR_TEXTURE_2D_ARRAY ? s.volume : 1;
                d.mipmapLevelCount = levels;
                d.storageMode = s.format == 7 ? MTLStorageModeShared
                                              : MTLStorageModePrivate;
                d.usage = MTLTextureUsageShaderRead |
                          MTLTextureUsageShaderWrite |
                          MTLTextureUsagePixelFormatView;
                s.sampledDepth = [r->device newTextureWithDescriptor:d];
                if (!s.sampledDepth) {
                    return -3;
                }
                bytes = s.sampledDepth.allocatedSize;
                int reserved = reserve_working(r, bytes);
                if (reserved) {
                    s.sampledDepth = nil;
                    return reserved;
                }
                s.depthCopy = add_derived(r, s, 0, s.sampledDepth, bytes);
            }
            touch_derived(r, s.depthCopy, nil);
            flush_render(r);
            id<MTLCommandBuffer> command = ordered_command(r);
            id<MTLComputeCommandEncoder> compute =
                [command computeCommandEncoder];
            profile_name(compute, "depth-textures");
            if (!compute) {
                return -4;
            }
            [compute setComputePipelineState:r->depthSampling];
            if (s.depthWords) {
                [compute setBuffer:s.depthWords offset:0 atIndex:1];
            } else {
                const uint32_t zero = 0;
                [compute setBytes:&zero length:sizeof(zero) atIndex:1];
            }
            for (unsigned face = 0; face < faces; face++) {
                for (unsigned level = 0; level < levels; level++) {
                    MetalSurface *depth = depth_view(s, face, level, 0);
                    id<MTLTexture> sampled = [s.depthCopy.texture
                        newTextureViewWithPixelFormat:s.depthCopy.texture
                                                          .pixelFormat
                                          textureType:MTLTextureType2D
                                               levels:NSMakeRange(level, 1)
                                               slices:NSMakeRange(face, 1)];
                    if (!depth.depthTexture || !sampled) {
                        [compute endEncoding];
                        return -3;
                    }
                    ThufurMipImage image;
                    if (!thufur_mip_image(s.width, s.height, 1, levels,
                                          face * levels + level, faces,
                                          thufur_depth_unit(s.format), 0, 0, 0,
                                          &image)) {
                        [compute endEncoding];
                        return -1;
                    }
                    uint32_t layout[] = {s.format == 7 ? 256u : 0u, compare,
                                         (uint32_t)(image.offset / 4), 0};
                    [compute setBytes:layout length:sizeof(layout) atIndex:0];
                    [compute setTexture:depth.depthTexture atIndex:0];
                    [compute setTexture:sampled atIndex:1];
                    [compute dispatchThreads:MTLSizeMake(depth.width,
                                                         depth.height, 1)
                        threadsPerThreadgroup:MTLSizeMake(8, 8, 1)];
                }
            }
            [compute endEncoding];
            int result = submit_batched(r, command);
            if (!result) {
                touch_derived(r, s.depthCopy, command);
                s.depthCompare = compare == 1 ? (s.format == 7 ? 2 : 1) : 0;
                s.depthPrepared = YES;
                s.depthSamplingMode = compare;
                s.sampledGeneration = s.depthGeneration;
                MTLTextureSwizzle raw = s.format == 7 ? MTLTextureSwizzleGreen
                                                      : MTLTextureSwizzleRed;
                s.sampledDepth = [s.depthCopy.texture
                    newTextureViewWithPixelFormat:s.depthCopy.texture
                                                      .pixelFormat
                                      textureType:s.depthCopy.texture
                                                      .textureType
                                           levels:NSMakeRange(0, levels)
                                           slices:NSMakeRange(0, faces)
                                          swizzle:
                                              MTLTextureSwizzleChannelsMake(
                                                  MTLTextureSwizzleRed,
                                                  compare == 2
                                                      ? MTLTextureSwizzleZero
                                                      : raw,
                                                  compare == 2
                                                      ? MTLTextureSwizzleZero
                                                      : raw,
                                                  MTLTextureSwizzleOne)];
                s.sampledCube = nil;
                s.samplingView = nil;
                if (!s.sampledDepth) {
                    return -3;
                }
            }
            return result;
        }
    }
}

static int prepare(void *opaque, uint32_t sid, uint32_t compare)
{
    MetalContext *r = (__bridge MetalContext *)opaque;
    return draw_queue_status(r,
                             ^{
                               return prepare_depth(r, sid, compare);
                             })
               ? 0
               : prepare_depth(r, sid, compare);
}

EXPORT const ThufurSVGA3DDepthTextures *thufur_svga3d_depth_textures(void)
{
    static const ThufurSVGA3DDepthTextures api = {sizeof(api), prepare};
    return &api;
}
