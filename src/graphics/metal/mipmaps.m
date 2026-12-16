#include "internal.h"
#include "thufur/pixels.h"
#include "thufur/guest.h"
#include "mipmaps-source.h"

static int tiled_mips(MetalContext *r, MetalSurface *s, uint32_t filter)
{
    uint32_t unit = thufur_mip_native_unit(s.format);
    ThufurMipTile tile;
    if (!thufur_mip_tile(s.width, s.height, unit, filter, 0, &tile)) {
        return -1;
    }
    if (!r->mipPipelines[filter - 1]) {
        NSError *error = nil;
        if (!r->mipLibrary) {
            r->mipLibrary =
                builtin_library(r->device, @(mipmaps_source), "mipmaps");
        }
        id<MTLFunction> function = [r->mipLibrary
            newFunctionWithName:filter == 1 ? @"mip_point" : @"mip_linear"];
        if (function) {
            r->mipPipelines[filter - 1] = compute_state(r, function, &error);
        }
        if (!r->mipPipelines[filter - 1]) {
            metal_report(THUFUR_REPORT_ERROR,
                         error.description.UTF8String ?: "allocation failed",
                         "Building the built-in mipmap pipeline failed");
            return -4;
        }
    }
    flush_render(r);
    BOOL pooled = r->imageLease;
    id<MTLBuffer> storage =
        pooled ? r->imageScratch : staging_buffer(r, tile.bytes);
    if (!storage) {
        return r->failed ? -4 : -3;
    }
    if (pooled && (tile.bytes > storage.length ||
                   track_working(r, storage, storage.allocatedSize))) {
        return -2;
    }
    id<MTLCommandBuffer> command = operation_command(r);
    uint32_t faces = thufur_texture_layers(s.kind, s.volume);
    for (uint32_t level = 1; level < s.texture.mipmapLevelCount; level++) {
        uint32_t width = MAX(1u, s.width >> (level - 1));
        uint32_t height = MAX(1u, s.height >> (level - 1));
        uint32_t sourceDepth =
            s.kind == THUFUR_TEXTURE_3D ? MAX(1u, s.volume >> (level - 1)) : 1;
        uint32_t depth = MAX(1u, sourceDepth / 2);
        for (uint32_t face = 0; face < faces; face++) {
            for (uint32_t z = 0; z < depth; z++) {
                uint32_t numerator =
                    (2 * z + 1) * sourceDepth - (filter == 2 ? depth : 0);
                uint32_t sourceZ = numerator / (2 * depth);
                struct {
                    uint32_t format;
                    float z;
                } parameters = {s.format,
                                (float)(numerator % (2 * depth)) / (2 * depth)};
                for (uint32_t y = 0; y < MAX(1u, height / 2); y += tile.rows) {
                    if (!thufur_mip_tile(width, height, unit, filter, y,
                                         &tile) ||
                        tile.bytes > storage.length) {
                        return -1;
                    }
                    id<MTLBlitCommandEncoder> read =
                        [command blitCommandEncoder];
                    if (!read) {
                        return -4;
                    }
                    for (uint32_t slice = 0;
                         slice < (filter == 2 && parameters.z > 0 ? 2u : 1u);
                         slice++) {
                        [read copyFromTexture:s.texture
                                         sourceSlice:face
                                         sourceLevel:level - 1
                                        sourceOrigin:MTLOriginMake(
                                                         0, tile.source_y,
                                                         MIN(sourceZ + slice,
                                                             sourceDepth - 1))
                                          sourceSize:MTLSizeMake(
                                                         width,
                                                         tile.source_rows, 1)
                                            toBuffer:storage
                                   destinationOffset:slice *
                                                     tile.source_slice_stride
                              destinationBytesPerRow:tile.source_stride
                            destinationBytesPerImage:(size_t)
                                                         tile.source_stride *
                                                     tile.source_rows];
                    }
                    [read endEncoding];
                    id<MTLComputeCommandEncoder> compute =
                        [command computeCommandEncoder];
                    profile_name(compute, "mipmaps");
                    if (!compute) {
                        return -4;
                    }
                    [compute
                        setComputePipelineState:r->mipPipelines[filter - 1]];
                    [compute setBuffer:storage offset:0 atIndex:0];
                    [compute setBuffer:storage
                                offset:tile.output_offset
                               atIndex:1];
                    [compute setBytes:&tile length:sizeof(tile) atIndex:2];
                    if (filter == 2) {
                        [compute setBytes:&parameters
                                   length:sizeof(parameters)
                                  atIndex:3];
                    }
                    [compute dispatchThreads:MTLSizeMake(tile.target_width,
                                                         tile.rows, 1)
                        threadsPerThreadgroup:MTLSizeMake(8, 8, 1)];
                    [compute endEncoding];
                    id<MTLBlitCommandEncoder> write =
                        [command blitCommandEncoder];
                    if (!write) {
                        return -4;
                    }
                    [write copyFromBuffer:storage
                               sourceOffset:tile.output_offset
                          sourceBytesPerRow:tile.target_stride
                        sourceBytesPerImage:(size_t)tile.target_stride *
                                            tile.rows
                                 sourceSize:MTLSizeMake(tile.target_width,
                                                        tile.rows, 1)
                                  toTexture:s.texture
                           destinationSlice:face
                           destinationLevel:level
                          destinationOrigin:MTLOriginMake(0, tile.target_y, z)];
                    [write endEncoding];
                }
            }
        }
    }
    /* The readback lease reuses this scratch for its next depth/image tile.
     * Retire this generation before allowing that reuse or returning it. */
    return pooled ? finish(r, command) : submit_staging(r, command, storage);
}

static int generate_mipmaps(void *opaque, uint32_t sid, uint32_t filter)
{
    MetalContext *r = (__bridge MetalContext *)opaque;
    if (!r || sid >= IMAGE_IDS || filter < 1 || filter > 2) {
        return -1;
    }
    @autoreleasepool {
        @synchronized(context_lock(r)) {
            MetalSurface *s = surface_at(r, sid);
            if (!s.texture || s.texture.mipmapLevelCount < 2 || s.samples > 1 ||
                !thufur_mip_native_unit(s.format) || s.packedPixels) {
                return -1;
            }
            if (r->failed) {
                return -4;
            }
            if (filter == 1 || !thufur_render_unit(s.format)) {
                return tiled_mips(r, s, filter);
            }
            flush_render(r);
            id<MTLCommandBuffer> command = ordered_command(r);
            id<MTLBlitCommandEncoder> encoder = [command blitCommandEncoder];
            if (!encoder) {
                return -4;
            }
            [encoder generateMipmapsForTexture:s.texture];
            [encoder endEncoding];
            return submit_batched(r, command);
        }
    }
}

static int generate_view_now(void *opaque, uint32_t sid, uint32_t format,
                             ThufurTextureView range);

static int generate_view(void *opaque, uint32_t sid, uint32_t format,
                         ThufurTextureView range)
{
    MetalContext *r = (__bridge MetalContext *)opaque;
    /* Like a clear, it takes its turn behind draws still encoding. */
    if (r && atomic_load(&r->drawQueued) &&
        pthread_equal(pthread_self(), r->drawThread) && draw_queue_status(r, ^{
          resident_worker(r, YES);
          int status = generate_view_now(opaque, sid, format, range);
          resident_worker(r, NO);
          return status;
        })) {
        return 0;
    }
    return generate_view_now(opaque, sid, format, range);
}

static int generate_view_now(void *opaque, uint32_t sid, uint32_t format,
                             ThufurTextureView range)
{
    MetalContext *r = (__bridge MetalContext *)opaque;
    if (!r || sid >= IMAGE_IDS || !range.levels || !range.layers) {
        return -1;
    }
    @autoreleasepool {
        @synchronized(context_lock(r)) {
            MetalSurface *surface = surface_at(r, sid);
            BOOL srgb = format == 69 || format == 115 || format == 117;
            uint32_t interpreted = thufur_surface_storage_format(format);
            if (!surface.texture || surface.samples > 1 ||
                surface.packedPixels || thufur_surface_typeless(format) ||
                !thufur_surface_view_compatible(surface.format, interpreted) ||
                !thufur_render_unit(interpreted) ||
                thufur_texel_type(interpreted)) {
                return -1;
            }
            if (r->failed) {
                return -4;
            }
            if (srgb && prepare_srgb(r, surface)) {
                return -3;
            }
            // Cubes use array views so each face is filtered independently.
            uint32_t kind = surface.kind == THUFUR_TEXTURE_CUBE
                                ? THUFUR_TEXTURE_2D_ARRAY
                                : surface.kind;
            MetalSurface *view =
                sampling_view(surface, kind, range, interpreted);
            if (!view) {
                return -1;
            }
            if (range.levels == 1) {
                return 0;
            }
            flush_render(r);
            id<MTLCommandBuffer> command = ordered_command(r);
            id<MTLBlitCommandEncoder> encoder = [command blitCommandEncoder];
            if (!encoder) {
                return -4;
            }
            [encoder generateMipmapsForTexture:srgb ? view.srgbTexture
                                                    : view.texture];
            [encoder endEncoding];
            return submit_batched(r, command);
        }
    }
}

EXPORT const ThufurSVGA3DMipmaps *thufur_svga3d_mipmaps(void)
{
    static const ThufurSVGA3DMipmaps api = {sizeof(api), generate_mipmaps,
                                            mip_read, mip_read_regions,
                                            generate_view};
    return &api;
}
