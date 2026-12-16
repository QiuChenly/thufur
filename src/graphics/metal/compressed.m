#include "internal.h"
#include "thufur/pixels.h"

int compressed_supported(void *opaque, uint32_t format)
{
    MetalContext *r = (__bridge MetalContext *)opaque;
    return r && thufur_compressed_unit(format) &&
           r->device.supportsBCTextureCompression;
}

int compressed_define(void *opaque, uint32_t sid, uint32_t width,
                      uint32_t height, uint32_t depth, uint32_t kind,
                      uint32_t format, uint32_t levels)
{
    @autoreleasepool {
        MetalContext *r = (__bridge MetalContext *)opaque;
        uint64_t bytes = thufur_compressed_texture_size(width, height, depth,
                                                        kind, levels, format);
        if (!r || sid >= IMAGE_IDS || !bytes ||
            !compressed_supported(opaque, format)) {
            return -1;
        }
        @synchronized(context_lock(r)) {
            if (r->failed) {
                return -4;
            }
            MetalSurface *old = surface_at(r, sid);
            int result = reserve_image(r, sid, old.bytes, bytes);
            if (result) {
                return result;
            }
            MetalPending *last = r->pending.lastObject;
            MTLTextureDescriptor *d = [MTLTextureDescriptor new];
            d.textureType = kind == THUFUR_TEXTURE_CUBE ? MTLTextureTypeCube
                            : kind == THUFUR_TEXTURE_3D ? MTLTextureType3D
                            : kind == THUFUR_TEXTURE_2D_ARRAY
                                ? MTLTextureType2DArray
                                : MTLTextureType2D;
            d.width = width;
            d.height = height;
            d.depth = kind == THUFUR_TEXTURE_3D ? depth : 1;
            d.arrayLength = kind == THUFUR_TEXTURE_2D_ARRAY ? depth : 1;
            d.mipmapLevelCount = levels;
            d.pixelFormat = native_color_format(format);
            d.storageMode = MTLStorageModeShared;
            d.usage =
                MTLTextureUsageShaderRead | MTLTextureUsagePixelFormatView;
            id<MTLTexture> texture = [r->device newTextureWithDescriptor:d];
            if (!texture) {
                return -3;
            }
            bytes = texture.allocatedSize;
            result = reserve_image(r, sid, old.bytes, bytes);
            if (result) {
                return result;
            }
            uint32_t unit = thufur_compressed_unit(format);
            size_t pitch = (size_t)((width + 3) / 4) * unit;
            NSMutableData *zero =
                r->resident[@(sid)] ? r->imagePixels : working_data(r, pitch);
            if (!zero || zero.length < pitch ||
                (r->resident[@(sid)] && r->imageLease)) {
                return -3;
            }
            memset(zero.mutableBytes, 0, pitch);
            for (unsigned face = 0; face < thufur_texture_layers(kind, depth);
                 ++face) {
                for (unsigned level = 0; level < levels; ++level) {
                    uint32_t w = MAX(1u, width >> level),
                             h = MAX(1u, height >> level),
                             z = kind == THUFUR_TEXTURE_3D
                                     ? MAX(1u, depth >> level)
                                     : 1;
                    size_t row = (size_t)((w + 3) / 4) * unit;
                    for (unsigned slice = 0; slice < z; ++slice) {
                        for (unsigned y = 0; y < h; y += 4) {
                            [texture
                                replaceRegion:MTLRegionMake3D(0, y, slice, w,
                                                              MIN(4u, h - y), 1)
                                  mipmapLevel:level
                                        slice:face
                                    withBytes:zero.bytes
                                  bytesPerRow:row
                                bytesPerImage:row];
                        }
                    }
                }
            }
            MetalSurface *s = [MetalSurface new];
            s.width = width;
            s.height = height;
            s.volume = depth;
            s.kind = kind;
            s.format = format;
            s.texture = texture;
            s.bytes = bytes;
            discard_derived(r, old);
            retire_resource(r, old.bytes, last);
            resident_storage(r, sid, old.bytes, bytes);
            r->bytes = r->bytes - old.bytes + bytes;
            if (old) {
                dx_invalidate_tables(r);
            }
            r->surfaces[sid] = s;
            return 0;
        }
    }
}

int compressed_transfer(MetalContext *r, MetalSurface *s, uint32_t face,
                        uint32_t level, void *pixels, size_t bytes, BOOL upload)
{
    if (!s.texture || level >= s.texture.mipmapLevelCount ||
        face >= thufur_texture_layers(s.kind, s.volume)) {
        return -1;
    }
    uint32_t w = MAX(1u, s.width >> level), h = MAX(1u, s.height >> level),
             z = s.kind == THUFUR_TEXTURE_3D ? MAX(1u, s.volume >> level) : 1;
    size_t row = (size_t)((w + 3) / 4) * thufur_compressed_unit(s.format),
           image = row * ((h + 3) / 4);
    if (bytes != image * z) {
        return -1;
    }
    if (drain(r)) {
        return -4;
    }
    MTLRegion region = MTLRegionMake3D(0, 0, 0, w, h, z);
    if (upload) {
        [s.texture replaceRegion:region
                     mipmapLevel:level
                           slice:face
                       withBytes:pixels
                     bytesPerRow:row
                   bytesPerImage:image];
    } else {
        [s.texture getBytes:pixels
                bytesPerRow:row
              bytesPerImage:image
                 fromRegion:region
                mipmapLevel:level
                      slice:face];
    }
    return 0;
}
