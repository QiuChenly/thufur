#include "internal.h"
#include "thufur/pixels.h"
#include "thufur/device.h"
#include "thufur/svga3d/image-io.h"

enum {
    IMAGE_BYTES = 8 * 1024 * 1024,
    PLANE_ROWS = 256,
    STENCIL_OFFSET = IMAGE_BYTES
};

static void *workspace_acquire(void *opaque)
{
    MetalContext *r = (__bridge MetalContext *)opaque;
    if (!r) {
        return NULL;
    }
    if (r->imagePixels && !r->imageLease && !r->failed) {
        r->imageLease = YES;
        return r->imagePixels.mutableBytes;
    }
    @autoreleasepool {
        @synchronized(context_lock(r)) {
            if (r->failed || r->imageLease) {
                return NULL;
            }
            if (!r->imagePixels) {
                ThufurMipTile tile;
                if (!thufur_mip_tile(THUFUR_TEXTURE_DIMENSION,
                                     THUFUR_TEXTURE_DIMENSION, 16, 2, 0,
                                     &tile)) {
                    return NULL;
                }
                NSMutableData *pixels = working_data(r, IMAGE_BYTES);
                id<MTLBuffer> scratch = working_buffer(
                    r, MAX(tile.bytes, STENCIL_OFFSET + IMAGE_BYTES / 4),
                    MTLResourceStorageModeShared);
                if (!pixels || !scratch) {
                    return NULL;
                }
                r->imagePixels = pixels;
                r->imageScratch = scratch;
            }
            r->imageLease = YES;
            return r->imagePixels.mutableBytes;
        }
    }
}

static void workspace_release(void *opaque)
{
    MetalContext *r = (__bridge MetalContext *)opaque;
    if (r) {
        r->imageLease = NO;
    }
}

static BOOL workspace_pixels(MetalContext *r, void *pixels, size_t bytes)
{
    return r->imageLease && pixels == r->imagePixels.mutableBytes &&
           bytes <= r->imagePixels.length;
}

/* Raw CPU mirrors use dense face/mip storage, unlike a guest MOB's pitch. */
uint64_t image_storage_offset(MetalSurface *s, unsigned face, unsigned level,
                              unsigned levels, unsigned unit)
{
    unsigned depth = s.kind == THUFUR_TEXTURE_3D ? s.volume : 1;
    uint64_t offset =
        face * thufur_texture_size(s.width, s.height, depth, depth > 1 ? 4 : 2,
                                   levels, unit);
    for (unsigned i = 0; i < level; i++) {
        offset += (uint64_t)MAX(1u, s.width >> i) * MAX(1u, s.height >> i) *
                  MAX(1u, depth >> i) * unit;
    }
    return offset;
}

static int depth_regions(MetalContext *r, MetalSurface *s, unsigned face,
                         unsigned level, const ThufurTransferPlan *plan,
                         unsigned count, void *pixels, size_t bytes,
                         BOOL upload, unsigned width, unsigned rows)
{
    if (upload) {
        depth_written(s);
    }
    NSUInteger strides[2] = {
        ((NSUInteger)width * (s.format == 8 ? 2 : 4) + 255) & ~255ULL,
        ((NSUInteger)width + 255) & ~255ULL};
    uint64_t scratch =
        (strides[0] + (s.stencilTexture ? strides[1] : 0)) * rows;
    BOOL pooled = workspace_pixels(r, pixels, bytes);
    int status = pooled
                     ? track_working(r, r->imagePixels, r->imagePixels.length)
                     : reserve_transient(r, bytes + scratch);
    if (status) {
        return status;
    }
    id<MTLBuffer> buffers[2] = {nil, nil};
    NSUInteger offsets[2] = {0, pooled ? STENCIL_OFFSET : 0};
    for (unsigned plane = 0; plane < (s.stencilTexture ? 2u : 1u); plane++) {
        buffers[plane] = pooled ? r->imageScratch
                                : working_buffer(r, strides[plane] * rows,
                                                 MTLResourceStorageModeShared);
        if (!buffers[plane]) {
            return -3;
        }
        if (pooled &&
            (offsets[plane] + strides[plane] * rows > buffers[plane].length ||
             track_working(r, buffers[plane], buffers[plane].allocatedSize))) {
            return -2;
        }
    }
    uint64_t allocated =
        buffers[0].allocatedSize + (pooled ? 0 : buffers[1].allocatedSize);
    if (allocated > thufur_transient_bytes() - bytes) {
        return -2;
    }
    /* The buffers now carry their allocated-size charges. Reserve the peer's
     * host-owned packed bytes beside them, including Metal's page padding. */
    status = pooled ? 0 : reserve_working(r, bytes);
    if (status) {
        return status;
    }
    unsigned unit = thufur_depth_unit(s.format);
    uint64_t base = image_storage_offset(s, face, level,
                                         s.depthTexture.mipmapLevelCount, unit);
    uint8_t *retained = s.depthWords.contents;
    size_t offset = 0;
    for (unsigned i = 0; i < count; i++) {
        const ThufurTransferRect *box = &plan->rects[i];
        unsigned x = box->surface_offset % plan->surface_stride / unit,
                 y = box->surface_offset / plan->surface_stride,
                 w = box->row_bytes / unit;
        for (unsigned at = 0; at < box->rows; at += rows) {
            unsigned h = MIN(rows, box->rows - at);
            uint8_t *raw = (uint8_t *)pixels + offset;
            if (upload) {
                for (unsigned plane = 0; plane < (s.stencilTexture ? 2u : 1u);
                     plane++) {
                    if (!thufur_depth_native_pack(
                            raw,
                            (uint8_t *)buffers[plane].contents + offsets[plane],
                            strides[plane], w, h, s.format, plane)) {
                        return -1;
                    }
                }
            }
            id<MTLCommandBuffer> command = ordered_command(r);
            id<MTLBlitCommandEncoder> encoder = [command blitCommandEncoder];
            if (!encoder) {
                return -4;
            }
            for (unsigned plane = 0; plane < (s.stencilTexture ? 2u : 1u);
                 plane++) {
                id<MTLTexture> texture =
                    plane ? s.stencilTexture : s.depthTexture;
                if (upload) {
                    [encoder copyFromBuffer:buffers[plane]
                               sourceOffset:offsets[plane]
                          sourceBytesPerRow:strides[plane]
                        sourceBytesPerImage:strides[plane] * h
                                 sourceSize:MTLSizeMake(w, h, 1)
                                  toTexture:texture
                           destinationSlice:face
                           destinationLevel:level
                          destinationOrigin:MTLOriginMake(x, y + at, 0)];
                } else {
                    [encoder copyFromTexture:texture
                                     sourceSlice:face
                                     sourceLevel:level
                                    sourceOrigin:MTLOriginMake(x, y + at, 0)
                                      sourceSize:MTLSizeMake(w, h, 1)
                                        toBuffer:buffers[plane]
                               destinationOffset:offsets[plane]
                          destinationBytesPerRow:strides[plane]
                        destinationBytesPerImage:strides[plane] * h];
                }
            }
            [encoder endEncoding];
            status = finish(r, command);
            if (status) {
                return status;
            }
            if (!upload) {
                memset(raw, 0, (size_t)box->row_bytes * h);
                if (retained) {
                    for (unsigned row = 0; row < h; row++) {
                        memcpy(raw + (size_t)row * box->row_bytes,
                               retained + base + box->surface_offset +
                                   (uint64_t)(at + row) * plan->surface_stride,
                               box->row_bytes);
                    }
                }
                for (unsigned plane = 0; plane < (s.stencilTexture ? 2u : 1u);
                     plane++) {
                    if (!thufur_depth_native_unpack(
                            (uint8_t *)buffers[plane].contents + offsets[plane],
                            raw, strides[plane], w, h, s.format, plane)) {
                        return -4;
                    }
                }
            }
            if (retained) {
                for (unsigned row = 0; row < h; row++) {
                    memcpy(retained + base + box->surface_offset +
                               (uint64_t)(at + row) * plan->surface_stride,
                           raw + (size_t)row * box->row_bytes, box->row_bytes);
                }
            }
            offset += (size_t)box->row_bytes * h;
        }
    }
    return 0;
}

static int color_regions_io(MetalContext *r, MetalSurface *s, unsigned face,
                            unsigned level, const ThufurTransferPlan *plan,
                            unsigned count, void *pixels, size_t bytes,
                            BOOL upload, unsigned width, unsigned rows)
{
    unsigned unit = thufur_texel_unit(s.format) ?: 4;
    BOOL convert = upload && surface_rewritten(s);
    size_t scratch =
        convert ? (size_t)width * rows * (s.packedPixels ? 16 : unit) : 0;
    BOOL pooled = workspace_pixels(r, pixels, bytes);
    int status = pooled
                     ? track_working(r, r->imagePixels, r->imagePixels.length)
                     : reserve_transient(r, bytes + scratch);
    if (status) {
        return status;
    }
    NSMutableData *staging =
        scratch && !pooled ? working_data(r, scratch) : nil;
    void *converted = pooled ? r->imageScratch.contents : staging.mutableBytes;
    if (scratch &&
        (!converted || (pooled && scratch > r->imageScratch.length))) {
        return -3;
    }
    if (scratch && pooled &&
        track_working(r, r->imageScratch, r->imageScratch.allocatedSize)) {
        return -2;
    }
    uint64_t base =
        image_storage_offset(s, face, level, s.texture.mipmapLevelCount, unit);
    uint8_t *retained = s.packedPixels.mutableBytes;
    uint64_t slice =
        (uint64_t)plan->surface_stride * MAX(1u, s.height >> level);
    size_t offset = 0;
    for (unsigned i = 0; i < count; i++) {
        const ThufurTransferRect *box = &plan->rects[i];
        unsigned x = box->surface_offset % plan->surface_stride / unit,
                 y = box->surface_offset % slice / plan->surface_stride,
                 z = box->surface_offset / slice, w = box->row_bytes / unit;
        for (unsigned dz = 0; dz < box->depth; dz++) {
            unsigned step = convert ? rows : box->rows;
            for (unsigned at = 0; at < box->rows; at += step) {
                unsigned h = MIN(step, box->rows - at);
                uint8_t *raw = (uint8_t *)pixels + offset;
                size_t span = (size_t)box->row_bytes * h;
                if (retained) {
                    for (unsigned row = 0; row < h; row++) {
                        uint8_t *mirror =
                            retained + base + box->surface_offset +
                            (uint64_t)dz * slice +
                            (uint64_t)(at + row) * plan->surface_stride;
                        memcpy(upload ? mirror
                                      : raw + (size_t)row * box->row_bytes,
                               upload ? raw + (size_t)row * box->row_bytes
                                      : mirror,
                               box->row_bytes);
                    }
                }
                MTLRegion region = MTLRegionMake3D(x, y + at, z + dz, w, h, 1);
                if (upload) {
                    void *source = raw;
                    unsigned nativeUnit = unit;
                    if (s.packedPixels) {
                        if (!thufur_texel_expand(raw, w * h, s.format,
                                                 converted)) {
                            return -1;
                        }
                        source = converted;
                        nativeUnit = 16;
                    } else if (convert) {
                        memcpy(converted, raw, span);
                        source = converted;
                        if (s.format == 1) {
                            thufur_pixels_opaque(source, span);
                        } else {
                            thufur_pixels_native16(source, span, s.format, 1);
                        }
                    }
                    [s.texture replaceRegion:region
                                 mipmapLevel:level
                                       slice:face
                                   withBytes:source
                                 bytesPerRow:w * nativeUnit
                               bytesPerImage:(size_t)w * h * nativeUnit];
                } else if (!retained) {
                    [s.texture getBytes:raw
                            bytesPerRow:box->row_bytes
                          bytesPerImage:span
                             fromRegion:region
                            mipmapLevel:level
                                  slice:face];
                    if (s.format == 1 && !s.atomicViews) {
                        thufur_pixels_opaque(raw, span);
                    } else if (s.format == 4 || s.format == 6) {
                        thufur_pixels_native16(raw, span, s.format, 0);
                    }
                }
                offset += span;
            }
        }
    }
    return 0;
}

/* Reads plain color regions through a GPU copy into a staging buffer, ordered
 * after the work that drew them so that one wait covers both; getBytes would
 * detile on the CPU, several times slower for a window's back buffer. -3 when
 * no staging buffer fits, and the caller reads on the CPU. */
static int read_color_copy(MetalContext *r, MetalSurface *s, unsigned face,
                           unsigned level, const ThufurTransferPlan *plan,
                           unsigned count, void *pixels, size_t bytes)
{
    id<MTLBuffer> buffer = staging_buffer(r, bytes);
    if (!buffer) {
        return r->failed ? -4 : -3;
    }
    id<MTLCommandBuffer> command = ordered_command(r);
    id<MTLBlitCommandEncoder> encoder = [command blitCommandEncoder];
    if (!encoder) {
        return -4;
    }
    size_t offset = 0;
    for (unsigned i = 0; i < count; i++) {
        const ThufurTransferRect *box = &plan->rects[i];
        size_t span = (size_t)box->row_bytes * box->rows;
        [encoder copyFromTexture:s.texture
                         sourceSlice:face
                         sourceLevel:level
                        sourceOrigin:MTLOriginMake(box->surface_offset %
                                                       plan->surface_stride / 4,
                                                   box->surface_offset /
                                                       plan->surface_stride,
                                                   0)
                          sourceSize:MTLSizeMake(box->row_bytes / 4, box->rows,
                                                 1)
                            toBuffer:buffer
                   destinationOffset:offset
              destinationBytesPerRow:box->row_bytes
            destinationBytesPerImage:span];
        offset += span;
    }
    [encoder endEncoding];
    int status = finish(r, command);
    if (!status) {
        memcpy(pixels, buffer.contents, bytes);
        if (s.format == 1 && !s.atomicViews) {
            thufur_pixels_opaque(pixels, bytes);
        }
    }
    staging_return(r, buffer);
    return status;
}

static int transfer_regions(void *opaque, uint32_t sid, uint32_t face,
                            uint32_t level, const ThufurTransferPlan *plan,
                            uint32_t count, void *pixels, size_t bytes,
                            uint32_t upload)
{
    MetalContext *r = (__bridge MetalContext *)opaque;
    if (!r || sid >= IMAGE_IDS || !pixels || !plan || upload > 1 ||
        level >= THUFUR_ALPHA_MIP_LEVELS) {
        return -1;
    }
    @autoreleasepool {
        @synchronized(context_lock(r)) {
            MetalSurface *s = surface_at(r, sid);
            if (s.samples > 1) {
                if (!completed_regions_valid(s, face, level, plan, count,
                                             bytes)) {
                    return -1;
                }
                size_t offset = 0;
                for (unsigned i = 0; i < count; i++) {
                    const ThufurTransferRect *box = &plan->rects[i];
                    size_t span = (size_t)box->row_bytes * box->rows;
                    int result = multisample_transfer(
                        opaque, sid, face,
                        box->surface_offset / plan->surface_stride, box->rows,
                        (uint8_t *)pixels + offset, span, upload);
                    if (result) {
                        return result;
                    }
                    offset += span;
                }
                return 0;
            }
            ThufurTransferPlan adjusted;
            if (s.format == 44) {
                if (level) {
                    return -1;
                }
                adjusted = *plan;
                s = image_region_plane(s, &adjusted, count);
                plan = &adjusted;
            }
            id<MTLTexture> texture = s.depthTexture ?: s.texture;
            unsigned unit = thufur_depth_unit(s.format) ?: thufur_texel_unit(s.format) ?: 4;
            unsigned depth =
                s.kind == THUFUR_TEXTURE_3D ? MAX(1u, s.volume >> level) : 1;
            if (!texture || s.samples > 1 ||
                level >= texture.mipmapLevelCount ||
                face >= thufur_texture_layers(s.kind, s.volume) ||
                thufur_image_transfer_regions(
                    plan, count, MAX(1u, s.width >> level),
                    MAX(1u, s.height >> level), depth, unit, bytes)) {
                return -1;
            }
            unsigned width = 0, rows = 0;
            for (unsigned i = 0; i < count; i++) {
                width = MAX(width, plan->rects[i].row_bytes / unit);
                rows =
                    MAX(rows, MIN((unsigned)PLANE_ROWS, plan->rects[i].rows));
            }
            rows = MIN(rows, IMAGE_BYTES / (width * 16));
            BOOL flat = YES;
            for (unsigned i = 0; i < count; i++) {
                flat &= plan->rects[i].depth == 1;
            }
            /* The image workspace reads under memory pressure, as eviction
             * does, and stays on the CPU. */
            if (!upload && !s.packedPixels && flat &&
                !workspace_pixels(r, pixels, bytes) &&
                color_regions(r, sid, face, level, plan, count, bytes)) {
                int status = read_color_copy(r, s, face, level, plan, count,
                                             pixels, bytes);
                if (status != -3) {
                    return status;
                }
            }
            if (drain(r)) {
                return -4;
            }
            if (r->profile) {
                fprintf(
                    stderr,
                    "thufur_metal image_regions sid=%u format=%u face=%u level=%u count=%u bytes=%zu upload=%u\n",
                    sid, s.format, face, level, count, bytes, upload);
            }
            return s.depthTexture
                       ? depth_regions(r, s, face, level, plan, count, pixels,
                                       bytes, upload, width, rows)
                       : color_regions_io(r, s, face, level, plan, count,
                                          pixels, bytes, upload, width, rows);
        }
    }
}

EXPORT const ThufurSVGA3DImageIO *thufur_svga3d_image_io(void)
{
    static const ThufurSVGA3DImageIO api = {sizeof(api), transfer_regions};
    return &api;
}

EXPORT const ThufurSVGA3DImageWorkspace *thufur_svga3d_image_workspace(void)
{
    static const ThufurSVGA3DImageWorkspace api = {
        sizeof(api), IMAGE_BYTES, workspace_acquire, workspace_release};
    return &api;
}
