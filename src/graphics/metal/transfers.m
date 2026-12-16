#include "internal.h"
#include "thufur/pixels.h"

/* Queue-owned staging preserves caller bytes without waiting for prior draws.
 */
static int upload_color_regions(MetalContext *r, MetalSurface *s, uint32_t face,
                                uint32_t level, const ThufurTransferPlan *plan,
                                uint32_t count, size_t bytes,
                                ThufurUploadFill fill, void *source)
{
    uint64_t before = r->profileWaitNs;
    uint64_t started = r->profile ? now_ns() : 0;
    id<MTLBuffer> staging = staging_buffer(r, bytes);
    if (!staging) {
        return r->failed ? -4 : -3;
    }
    int result = fill(source, staging.contents, bytes);
    if (result) {
        return result;
    }
    if (s.format == 1 && !s.atomicViews) {
        thufur_pixels_opaque(staging.contents, bytes);
    }
    id<MTLCommandBuffer> command = operation_command(r);
    id<MTLBlitCommandEncoder> encoder = [command blitCommandEncoder];
    if (!encoder) {
        return -4;
    }
    size_t offset = 0;
    for (uint32_t i = 0; i < count; i++) {
        const ThufurTransferRect *box = &plan->rects[i];
        [encoder copyFromBuffer:staging
                   sourceOffset:offset
              sourceBytesPerRow:box->row_bytes
            sourceBytesPerImage:0
                     sourceSize:MTLSizeMake(box->row_bytes / 4, box->rows, 1)
                      toTexture:s.texture
               destinationSlice:face
               destinationLevel:level
              destinationOrigin:MTLOriginMake(box->surface_offset %
                                                  plan->surface_stride / 4,
                                              box->surface_offset /
                                                  plan->surface_stride,
                                              0)];
        offset += (size_t)box->row_bytes * box->rows;
    }
    [encoder endEncoding];
    if (submit_staging(r, command, staging)) {
        return -4;
    }
    if (r->profile) {
        r->profileUploadWaitNs += r->profileWaitNs - before;
        r->profileUploadNs += now_ns() - started;
        r->profileUploadBytes += bytes;
    }
    return 0;
}

static int fill_copy(void *source, void *pixels, size_t bytes)
{
    memcpy(pixels, source, bytes);
    return 0;
}

static int transfer(void *opaque, uint32_t sid, uint32_t face, uint32_t level,
                    void *pixels, size_t bytes, BOOL upload)
{
    @autoreleasepool {
        MetalContext *r = (__bridge MetalContext *)opaque;
        if (!r || sid >= IMAGE_IDS || !pixels ||
            level >= THUFUR_ALPHA_MIP_LEVELS) {
            return -1;
        }
        @synchronized(context_lock(r)) {
            MetalSurface *s = surface_at(r, sid);
            if (thufur_compressed_unit(s.format)) {
                return compressed_transfer(r, s, face, level, pixels, bytes,
                                           upload);
            }
            if (thufur_depth_unit(s.format) && s.depthTexture) {
                return depth_storage_io(r, s, face, level, pixels, bytes,
                                        upload);
            }
            if (!s.texture || s.samples > 1 ||
                level >= s.texture.mipmapLevelCount ||
                face >= thufur_texture_layers(s.kind, s.volume)) {
                return -1;
            }
            uint32_t w = MAX(1u, s.width >> level),
                     h = MAX(1u, s.height >> level),
                     z = s.kind == THUFUR_TEXTURE_2D_ARRAY
                             ? 1
                             : MAX(1u, s.volume >> level),
                     unit = s.format == 44 ? 1 : thufur_texel_unit(s.format);
            unit = unit ? unit : 4;
            uint64_t required = (uint64_t)w * h * z * unit;
            if (s.format == 44) {
                required += required / 2;
            }
            if (bytes != required) {
                return -1;
            }
            if (upload && r->batch && s.kind != THUFUR_TEXTURE_3D &&
                (s.format == 1 || s.format == 2 || s.format == 68)) {
                ThufurTransferPlan plan = {
                    .total = bytes,
                    .surface_stride = w * 4,
                    .rects = {{.row_bytes = w * 4, .rows = h, .depth = 1}}};
                return upload_color_regions(r, s, face, level, &plan, 1, bytes,
                                            fill_copy, pixels);
            }
            uint64_t waitBefore = r->profileWaitNs;
            if (drain(r)) {
                return -4;
            }
            uint64_t started = r->profile ? now_ns() : 0;
            size_t offset = 0;
            if (s.packedPixels) {
                offset = image_storage_offset(s, face, level,
                                              s.texture.mipmapLevelCount, unit);
            }
            if (r->profile) {
                if (upload) {
                    r->profileUploadWaitNs += r->profileWaitNs - waitBefore;
                } else {
                    r->profileReadbackWaitNs += r->profileWaitNs - waitBefore;
                }
            }
            if (s.format == 44) {
                for (unsigned plane = 0; plane < 2; plane++) {
                    id<MTLTexture> texture =
                        plane ? s.chromaTexture : s.texture;
                    uint8_t *data =
                        (uint8_t *)pixels + (plane ? (uint64_t)w * h : 0);
                    MTLRegion region =
                        MTLRegionMake2D(0, 0, texture.width, texture.height);
                    if (upload) {
                        [texture replaceRegion:region
                                   mipmapLevel:0
                                         slice:face
                                     withBytes:data
                                   bytesPerRow:w
                                 bytesPerImage:(uint64_t)w * texture.height];
                    } else {
                        [texture getBytes:data
                              bytesPerRow:w
                            bytesPerImage:(uint64_t)w * texture.height
                               fromRegion:region
                              mipmapLevel:0
                                    slice:face];
                    }
                }
            } else if (upload) {
                NSMutableData *staging = nil;
                if (s.packedPixels) {
                    staging = working_data(r, (size_t)w * h * z * 16);
                    if (!staging) {
                        return -3;
                    }
                    if (!thufur_texel_expand(pixels, w * h * z, s.format,
                                             staging.mutableBytes)) {
                        return -1;
                    }
                    memcpy((unsigned char *)s.packedPixels.mutableBytes +
                               offset,
                           pixels, bytes);
                    pixels = staging.mutableBytes;
                    unit = 16;
                } else if ((s.format == 1 && !s.atomicViews) || s.format == 4 ||
                           s.format == 6) {
                    staging = working_data(r, bytes);
                    if (!staging) {
                        return -3;
                    }
                    memcpy(staging.mutableBytes, pixels, bytes);
                    if (s.format == 1 && !s.atomicViews) {
                        thufur_pixels_opaque(staging.mutableBytes, bytes);
                    } else {
                        thufur_pixels_native16(staging.mutableBytes, bytes,
                                               s.format, 1);
                    }
                    pixels = staging.mutableBytes;
                }
                [s.texture replaceRegion:MTLRegionMake3D(0, 0, 0, w, h, z)
                             mipmapLevel:level
                                   slice:face
                               withBytes:pixels
                             bytesPerRow:w * unit
                           bytesPerImage:w * h * unit];
            } else if (s.packedPixels) {
                memcpy(pixels,
                       (const unsigned char *)s.packedPixels.bytes + offset,
                       bytes);
            } else {
                [s.texture getBytes:pixels
                        bytesPerRow:w * unit
                      bytesPerImage:w * h * unit
                         fromRegion:MTLRegionMake3D(0, 0, 0, w, h, z)
                        mipmapLevel:level
                              slice:face];
                if (s.format == 1 && !s.atomicViews) {
                    thufur_pixels_opaque(pixels, bytes);
                } else if (s.format == 4 || s.format == 6) {
                    thufur_pixels_native16(pixels, bytes, s.format, 0);
                }
            }
            if (r->profile) {
                if (upload) {
                    r->profileUploadNs += now_ns() - started;
                    r->profileUploadBytes += bytes;
                } else {
                    r->profileReadbackNs += now_ns() - started;
                    r->profileReadbackBytes += bytes;
                }
            }
            return 0;
        }
    }
}
int upload(void *r, uint32_t sid, const void *pixels, size_t bytes)
{
    return transfer(r, sid, 0, 0, (void *)pixels, bytes, YES);
}
int readback(void *r, uint32_t sid, void *pixels, size_t bytes)
{
    return transfer(r, sid, 0, 0, pixels, bytes, NO);
}
int mip_upload(void *r, uint32_t sid, uint32_t face, uint32_t level,
               const void *pixels, size_t bytes)
{
    return transfer(r, sid, face, level, (void *)pixels, bytes, YES);
}
int mip_upload_regions(void *opaque, uint32_t sid, uint32_t face,
                       uint32_t level, const ThufurTransferPlan *plan,
                       uint32_t count, size_t bytes, ThufurUploadFill fill,
                       void *source)
{
    @autoreleasepool {
        MetalContext *r = (__bridge MetalContext *)opaque;
        if (!r || sid >= IMAGE_IDS || !fill || !plan ||
            level >= THUFUR_ALPHA_MIP_LEVELS) {
            return -1;
        }
        @synchronized(context_lock(r)) {
            MetalSurface *s = surface_at(r, sid);
            if (!s.texture || s.samples > 1 || s.kind == THUFUR_TEXTURE_3D ||
                (s.format != 1 && s.format != 2 && s.format != 68) ||
                level >= s.texture.mipmapLevelCount ||
                face >= thufur_texture_layers(s.kind, s.volume)) {
                return -1;
            }
            uint32_t width = MAX(1u, s.width >> level),
                     height = MAX(1u, s.height >> level);
            if (thufur_image_transfer_regions(plan, count, width, height, 1, 4,
                                              bytes)) {
                return -1;
            }
            return upload_color_regions(r, s, face, level, plan, count, bytes,
                                        fill, source);
        }
    }
}
int mip_read(void *r, uint32_t sid, uint32_t face, uint32_t level, void *pixels,
             size_t bytes)
{
    return transfer(r, sid, face, level, pixels, bytes, NO);
}
MetalSurface *color_regions(MetalContext *r, uint32_t sid, uint32_t face,
                            uint32_t level, const ThufurTransferPlan *plan,
                            uint32_t count, size_t bytes)
{
    MetalSurface *s = surface_at(r, sid);
    return sid >= IMAGE_IDS || !plan || !s.texture || s.samples > 1 ||
                   s.kind == THUFUR_TEXTURE_3D ||
                   (s.format != 1 && s.format != 2 && s.format != 68) ||
                   level >= s.texture.mipmapLevelCount ||
                   face >= thufur_texture_layers(s.kind, s.volume) ||
                   thufur_image_transfer_regions(
                       plan, count, MAX(1u, s.width >> level),
                       MAX(1u, s.height >> level), 1, 4, bytes)
               ? nil
               : s;
}

void read_color_regions(id<MTLTexture> texture, BOOL opaquePixels,
                        uint32_t face, uint32_t level,
                        const ThufurTransferPlan *plan, uint32_t count,
                        void *pixels)
{
    size_t offset = 0;
    for (uint32_t i = 0; i < count; i++) {
        const ThufurTransferRect *box = &plan->rects[i];
        MTLRegion region =
            MTLRegionMake2D(box->surface_offset % plan->surface_stride / 4,
                            box->surface_offset / plan->surface_stride,
                            box->row_bytes / 4, box->rows);
        [texture getBytes:(uint8_t *)pixels + offset
              bytesPerRow:box->row_bytes
            bytesPerImage:(size_t)box->row_bytes * box->rows
               fromRegion:region
              mipmapLevel:level
                    slice:face];
        offset += (size_t)box->row_bytes * box->rows;
    }
    if (opaquePixels) {
        thufur_pixels_opaque(pixels, offset);
    }
}

int mip_read_regions(void *opaque, uint32_t sid, uint32_t face, uint32_t level,
                     const ThufurTransferPlan *plan, uint32_t count,
                     void *pixels, size_t bytes)
{
    @autoreleasepool {
        MetalContext *r = (__bridge MetalContext *)opaque;
        if (!r || sid >= IMAGE_IDS || !pixels || !plan ||
            level >= THUFUR_ALPHA_MIP_LEVELS) {
            return -1;
        }
        @synchronized(context_lock(r)) {
            MetalSurface *s =
                color_regions(r, sid, face, level, plan, count, bytes);
            if (!s) {
                return -1;
            }
            uint64_t before = r->profileWaitNs;
            if (drain(r)) {
                return -4;
            }
            uint64_t started = r->profile ? now_ns() : 0;
            read_color_regions(s.texture, s.format == 1 && !s.atomicViews, face,
                               level, plan, count, pixels);
            if (r->profile) {
                r->profileReadbackWaitNs += r->profileWaitNs - before;
                r->profileReadbackNs += now_ns() - started;
                r->profileReadbackBytes += bytes;
            }
            return 0;
        }
    }
}
