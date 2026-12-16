#include "internal.h"
#include "thufur/pixels.h"

BOOL completed_regions_valid(MetalSurface *s, uint32_t face, uint32_t level,
                             const ThufurTransferPlan *plan, uint32_t count,
                             size_t bytes)
{
    if (!s || !plan || !count || count > THUFUR_TRANSFER_RECTS ||
        level >= THUFUR_ALPHA_MIP_LEVELS) {
        return NO;
    }
    if (s.format == 44) {
        if (level || plan[0].total > bytes ||
            plan[1].total != bytes - plan[0].total) {
            return NO;
        }
        for (unsigned i = 0; i < 2; i++) {
            ThufurTransferPlan adjusted = plan[i];
            MetalSurface *plane = image_region_plane(s, &adjusted, count);
            if (!plane || (plane.format == 84) != (i == 1) ||
                !completed_regions_valid(plane, face, level, &adjusted, count,
                                         plan[i].total)) {
                return NO;
            }
        }
        return YES;
    }
    id<MTLTexture> texture = s.depthTexture ?: s.texture;
    unsigned unit = thufur_depth_unit(s.format) ?: thufur_texel_unit(s.format) ?: 4;
    unit *= MAX(1u, s.samples);
    unsigned depth =
        s.kind == THUFUR_TEXTURE_3D ? MAX(1u, s.volume >> level) : 1;
    if (s.samples > 1) {
        if (level) {
            return NO;
        }
        for (unsigned i = 0; i < count; i++) {
            if (plan->rects[i].row_bytes != s.width * unit ||
                plan->rects[i].surface_offset % (s.width * unit) ||
                plan->rects[i].depth != 1) {
                return NO;
            }
        }
    }
    return texture && level < texture.mipmapLevelCount &&
           face < thufur_texture_layers(s.kind, s.volume) &&
           !thufur_image_transfer_regions(
               plan, count, MAX(1u, s.width >> level),
               MAX(1u, s.height >> level), depth, unit, bytes);
}

/* The frontend has retired every user of this source. Read shared color
 * storage directly; private depth uses a separate queue and fixed scratch,
 * so neither path takes a draw worker's monitor or joins later rendering. */
int read_completed_regions(MetalSurface *s, id<MTLCommandQueue> queue,
                           id<MTLBuffer> scratch, NSDictionary *programs,
                           uint32_t face, uint32_t level,
                           const ThufurTransferPlan *plan, uint32_t count,
                           void *pixels, size_t bytes)
{
    @autoreleasepool {
        if (!pixels ||
            !completed_regions_valid(s, face, level, plan, count, bytes)) {
            return -1;
        }
        if (s.format == 44) {
            size_t offset = 0;
            for (unsigned i = 0; i < 2; i++) {
                ThufurTransferPlan adjusted = plan[i];
                MetalSurface *plane = image_region_plane(s, &adjusted, count);
                int result = read_completed_regions(
                    plane, queue, scratch, programs, face, level, &adjusted,
                    count, (uint8_t *)pixels + offset, plan[i].total);
                if (result) {
                    return result;
                }
                offset += plan[i].total;
            }
            return 0;
        }
        if (s.samples > 1) {
            size_t offset = 0;
            for (unsigned i = 0; i < count; i++) {
                const ThufurTransferRect *box = &plan->rects[i];
                size_t span = (size_t)box->row_bytes * box->rows;
                int result = multisample_read(
                    s, programs, queue, scratch, face,
                    box->surface_offset / plan->surface_stride, box->rows,
                    (uint8_t *)pixels + offset, span);
                if (result) {
                    return result;
                }
                offset += span;
            }
            return 0;
        }
        id<MTLTexture> texture = s.depthTexture ?: s.texture;
        unsigned unit = thufur_depth_unit(s.format) ?: thufur_texel_unit(s.format) ?: 4;
        unsigned height = MAX(1u, s.height >> level);
        uint64_t slice = (uint64_t)plan->surface_stride * height;
        uint64_t base = image_storage_offset(s, face, level,
                                             texture.mipmapLevelCount, unit);
        const uint8_t *retained =
            s.depthTexture ? s.depthWords.contents : s.packedPixels.bytes;
        size_t offset = 0;
        for (unsigned i = 0; i < count; i++) {
            const ThufurTransferRect *box = &plan->rects[i];
            unsigned x = box->surface_offset % plan->surface_stride / unit,
                     y = box->surface_offset % slice / plan->surface_stride,
                     z = box->surface_offset / slice, w = box->row_bytes / unit;
            for (unsigned dz = 0; dz < box->depth; dz++) {
                for (unsigned row = 0; row < box->rows;) {
                    unsigned rows = box->rows - row;
                    unsigned planes = s.stencilTexture ? 2 : 1;
                    NSUInteger strides[] = {
                        (w * (s.format == 8 ? 2u : 4u) + 255u) & ~255u,
                        (w + 255u) & ~255u};
                    NSUInteger planeOffset =
                        s.stencilTexture
                            ? (scratch.length / 2) & ~(NSUInteger)255
                            : 0;
                    if (s.depthTexture) {
                        if (!queue || scratch.length < 65536 ||
                            w > THUFUR_TEXTURE_DIMENSION) {
                            return -1;
                        }
                        rows = MIN(rows, (s.stencilTexture ? planeOffset
                                                           : scratch.length) /
                                             strides[0]);
                        if (s.stencilTexture) {
                            rows = MIN(rows, (scratch.length - planeOffset) /
                                                 strides[1]);
                        }
                        if (!rows) {
                            return -1;
                        }
                    }
                    uint8_t *raw = (uint8_t *)pixels + offset;
                    if (retained) {
                        for (unsigned i = 0; i < rows; i++) {
                            memcpy(raw + (size_t)i * box->row_bytes,
                                   retained + base + box->surface_offset +
                                       (uint64_t)dz * slice +
                                       (uint64_t)(row + i) *
                                           plan->surface_stride,
                                   box->row_bytes);
                        }
                    }
                    if (s.depthTexture) {
                        id<MTLCommandBuffer> command =
                            new_command(queue, @"display read");
                        id<MTLBlitCommandEncoder> encoder =
                            [command blitCommandEncoder];
                        if (!encoder) {
                            return -3;
                        }
                        for (unsigned plane = 0; plane < planes; plane++) {
                            [encoder copyFromTexture:plane ? s.stencilTexture
                                                           : texture
                                             sourceSlice:face
                                             sourceLevel:level
                                            sourceOrigin:MTLOriginMake(
                                                             x, y + row, 0)
                                              sourceSize:MTLSizeMake(w, rows, 1)
                                                toBuffer:scratch
                                       destinationOffset:plane ? planeOffset : 0
                                  destinationBytesPerRow:strides[plane]
                                destinationBytesPerImage:strides[plane] * rows];
                        }
                        [encoder endEncoding];
                        [command commit];
                        [command waitUntilCompleted];
                        if (command.status != MTLCommandBufferStatusCompleted ||
                            command.error) {
                            return -4;
                        }
                        for (unsigned plane = 0; plane < planes; plane++) {
                            if (!thufur_depth_native_unpack(
                                    (uint8_t *)scratch.contents +
                                        (plane ? planeOffset : 0),
                                    raw, strides[plane], w, rows, s.format,
                                    plane)) {
                                return -4;
                            }
                        }
                    } else if (!retained) {
                        [texture getBytes:raw
                              bytesPerRow:box->row_bytes
                            bytesPerImage:(size_t)box->row_bytes * rows
                               fromRegion:MTLRegionMake3D(x, y + row, z + dz, w,
                                                          rows, 1)
                              mipmapLevel:level
                                    slice:face];
                        if (s.format == 1) {
                            thufur_pixels_opaque(raw,
                                                 (size_t)box->row_bytes * rows);
                        } else if (s.format == 4 || s.format == 6) {
                            thufur_pixels_native16(
                                raw, (size_t)box->row_bytes * rows, s.format,
                                0);
                        }
                    }
                    offset += (size_t)box->row_bytes * rows;
                    row += rows;
                }
            }
        }
        return 0;
    }
}

int read_completed(void *opaque, uint32_t sid, uint32_t face, uint32_t level,
                   const ThufurTransferPlan *plan, uint32_t count, void *pixels,
                   size_t bytes)
{
    MetalContext *r = (__bridge MetalContext *)opaque;
    MetalSurface *surface = r ? surface_at(r, sid) : nil;
    return r ? read_completed_regions(surface, r->displayQueue,
                                      r->displayScratch, r->multisampleReads,
                                      face, level, plan, count, pixels, bytes)
             : -1;
}
