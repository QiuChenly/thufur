#include "internal.h"
#include "thufur/pixels.h"

MetalSurface *depth_view(MetalSurface *s, uint32_t face, uint32_t level,
                         uint32_t layers)
{
    layers = MAX(1u, layers);
    if (!thufur_depth_unit(s.format)) {
        return !face && !level && layers == 1 ? s : nil;
    }
    if (!s.depthTexture || level >= s.depthTexture.mipmapLevelCount ||
        (uint64_t)face + layers > s.depthTexture.arrayLength) {
        return nil;
    }
    if (!face && !level && s.kind == THUFUR_TEXTURE_2D &&
        s.depthTexture.mipmapLevelCount == 1) {
        return s;
    }
    uint64_t key = (uint64_t)layers << 48 | (uint64_t)face << 16 | level;
    if (s.renderView && s.renderKey == key) {
        return s.renderView;
    }
    MetalSurface *view = [MetalSurface new];
    view.width = MAX(1u, s.width >> level);
    view.height = MAX(1u, s.height >> level);
    view.volume = layers;
    view.kind = layers > 1 ? THUFUR_TEXTURE_2D_ARRAY : THUFUR_TEXTURE_2D;
    view.root = s.root ?: s;
    view.format = s.format;
    view.samples = s.samples;
    MTLTextureType type = s.samples > 1
                              ? (layers > 1 ? MTLTextureType2DMultisampleArray
                                            : MTLTextureType2DMultisample)
                          : layers > 1 ? MTLTextureType2DArray
                                       : MTLTextureType2D;
    view.depthTexture = [s.depthTexture
        newTextureViewWithPixelFormat:s.depthTexture.pixelFormat
                          textureType:type
                               levels:NSMakeRange(level, 1)
                               slices:NSMakeRange(face, layers)];
    if (s.stencilTexture) {
        view.stencilTexture = [s.stencilTexture
            newTextureViewWithPixelFormat:MTLPixelFormatStencil8
                              textureType:type
                                   levels:NSMakeRange(level, 1)
                                   slices:NSMakeRange(face, layers)];
    }
    if (!view.depthTexture || (s.stencilTexture && !view.stencilTexture)) {
        return nil;
    }
    s.renderKey = key;
    s.renderView = view;
    return view;
}

int depth_storage_define(MetalContext *r, uint32_t sid, uint32_t width,
                         uint32_t height, uint32_t volume, uint32_t kind,
                         uint32_t format, uint32_t levels)
{
    format = thufur_depth_storage_format(format);
    uint32_t unit = thufur_depth_unit(format);
    uint64_t raw =
        thufur_depth_texture_size(width, height, volume, kind, format, levels);
    if (!raw) {
        return -1;
    }
    bool stencil = format == 9 || format == 10 || format == 61 || format == 80;
    uint64_t bytes = raw / unit * ((format == 8 ? 2 : 4) + stencil) +
                     (format == 7 ? raw : 0);
    @synchronized(context_lock(r)) {
        if (r->failed) {
            return -4;
        }
        int reserved = reserve_image(r, sid, surface_at(r, sid).bytes, bytes);
        if (reserved) {
            return reserved;
        }
        MetalPending *last = r->pending.lastObject;
        MetalSurface *s = [MetalSurface new];
        s.width = width;
        s.height = height;
        s.volume = volume;
        s.kind = kind;
        s.format = format;
        s.bytes = bytes;
        if (format == 7) {
            s.depthWords =
                [r->device newBufferWithLength:raw
                                       options:MTLResourceStorageModeShared];
            if (!s.depthWords) {
                return -3;
            }
            memset(s.depthWords.contents, 0, raw);
        }
        MTLTextureDescriptor *d = [MTLTextureDescriptor new];
        d.textureType = kind == THUFUR_TEXTURE_2D ? MTLTextureType2D
                                                  : MTLTextureType2DArray;
        d.arrayLength = thufur_texture_layers(kind, volume);
        d.width = width;
        d.height = height;
        d.depth = 1;
        d.mipmapLevelCount = levels;
        d.pixelFormat = format == 8 ? MTLPixelFormatDepth16Unorm
                                    : MTLPixelFormatDepth32Float;
        d.storageMode = MTLStorageModePrivate;
        d.usage = MTLTextureUsageRenderTarget | MTLTextureUsageShaderRead;
        s.depthTexture = [r->device newTextureWithDescriptor:d];
        if (stencil) {
            d.pixelFormat = MTLPixelFormatStencil8;
            s.stencilTexture = [r->device newTextureWithDescriptor:d];
        }
        if (!s.depthTexture || (stencil && !s.stencilTexture)) {
            return -3;
        }
        bytes = s.depthTexture.allocatedSize + s.stencilTexture.allocatedSize +
                s.depthWords.allocatedSize;
        reserved = reserve_image(r, sid, surface_at(r, sid).bytes, bytes);
        if (reserved) {
            return reserved;
        }
        s.bytes = bytes;
        id<MTLCommandBuffer> command = ordered_command(r);
        for (unsigned face = 0; face < d.arrayLength; face++) {
            for (unsigned level = 0; level < levels; level++) {
                MTLRenderPassDescriptor *pass =
                    [MTLRenderPassDescriptor renderPassDescriptor];
                pass.depthAttachment.texture = s.depthTexture;
                pass.depthAttachment.slice = face;
                pass.depthAttachment.level = level;
                pass.depthAttachment.loadAction = MTLLoadActionClear;
                pass.depthAttachment.storeAction = MTLStoreActionStore;
                pass.depthAttachment.clearDepth =
                    format == 7 ? thufur_depth32_encode(0) : 0;
                if (stencil) {
                    pass.stencilAttachment.texture = s.stencilTexture;
                    pass.stencilAttachment.slice = face;
                    pass.stencilAttachment.level = level;
                    pass.stencilAttachment.loadAction = MTLLoadActionClear;
                    pass.stencilAttachment.storeAction = MTLStoreActionStore;
                }
                id<MTLRenderCommandEncoder> encoder =
                    [command renderCommandEncoderWithDescriptor:pass];
                if (!encoder) {
                    return -4;
                }
                [encoder endEncoding];
            }
        }
        int result = submit_batched(r, command);
        if (result) {
            return result;
        }
        discard_derived(r, surface_at(r, sid));
        retire_resource(r, surface_at(r, sid).bytes, last);
        resident_storage(r, sid, surface_at(r, sid).bytes, bytes);
        r->bytes = r->bytes - surface_at(r, sid).bytes + bytes;
        r->surfaces[sid] = s;
        return 0;
    }
}

int depth_storage_io(MetalContext *r, MetalSurface *s, uint32_t face,
                     uint32_t level, void *pixels, size_t bytes, bool upload)
{
    if (upload) {
        depth_written(s);
    }
    ThufurMipImage image;
    uint32_t levels = (uint32_t)s.depthTexture.mipmapLevelCount,
             faces = (uint32_t)s.depthTexture.arrayLength;
    if (!s.depthTexture || s.samples > 1 || level >= levels || face >= faces ||
        !thufur_mip_image(s.width, s.height, 1, levels, face * levels + level,
                          faces, thufur_depth_unit(s.format), 0, 0, 0,
                          &image) ||
        bytes != image.bytes) {
        return -1;
    }
    if (drain(r)) {
        return -4;
    }
    NSMutableData *raw = upload ? nil : working_data(r, bytes);
    if (!upload && !raw) {
        return -3;
    }
    void *retained = s.depthWords.contents;
    if (retained && !upload) {
        memcpy(raw.mutableBytes, (const uint8_t *)retained + image.offset,
               bytes);
    }
    id<MTLBuffer> buffers[2];
    NSUInteger strides[2];
    for (unsigned plane = 0; plane < (s.stencilTexture ? 2u : 1u); plane++) {
        strides[plane] = ((NSUInteger)image.width * (plane           ? 1
                                                     : s.format == 8 ? 2
                                                                     : 4) +
                          255) &
                         ~255u;
        buffers[plane] = working_buffer(r, strides[plane] * image.height,
                                        MTLResourceStorageModeShared);
        if (!buffers[plane]) {
            return -3;
        }
        memset(buffers[plane].contents, 0, buffers[plane].length);
        if (upload && !thufur_depth_native_pack(
                          pixels, buffers[plane].contents, strides[plane],
                          image.width, image.height, s.format, plane)) {
            return -1;
        }
    }
    id<MTLCommandBuffer> command = ordered_command(r);
    id<MTLBlitCommandEncoder> encoder = [command blitCommandEncoder];
    if (!encoder) {
        return -4;
    }
    for (unsigned plane = 0; plane < (s.stencilTexture ? 2u : 1u); plane++) {
        id<MTLTexture> texture = plane ? s.stencilTexture : s.depthTexture;
        if (upload) {
            [encoder copyFromBuffer:buffers[plane]
                       sourceOffset:0
                  sourceBytesPerRow:strides[plane]
                sourceBytesPerImage:strides[plane] * image.height
                         sourceSize:MTLSizeMake(image.width, image.height, 1)
                          toTexture:texture
                   destinationSlice:face
                   destinationLevel:level
                  destinationOrigin:MTLOriginMake(0, 0, 0)];
        } else {
            [encoder copyFromTexture:texture
                             sourceSlice:face
                             sourceLevel:level
                            sourceOrigin:MTLOriginMake(0, 0, 0)
                              sourceSize:MTLSizeMake(image.width, image.height,
                                                     1)
                                toBuffer:buffers[plane]
                       destinationOffset:0
                  destinationBytesPerRow:strides[plane]
                destinationBytesPerImage:strides[plane] * image.height];
        }
    }
    [encoder endEncoding];
    int result = finish(r, command);
    if (result) {
        return result;
    }
    if (!upload) {
        for (unsigned plane = 0; plane < (s.stencilTexture ? 2u : 1u);
             plane++) {
            if (!thufur_depth_native_unpack(
                    buffers[plane].contents, raw.mutableBytes, strides[plane],
                    image.width, image.height, s.format, plane)) {
                return -4;
            }
        }
        memcpy(pixels, raw.bytes, bytes);
    }
    if (retained) {
        memcpy((uint8_t *)retained + image.offset, pixels, bytes);
    }
    return 0;
}
