#include "internal.h"
#include "thufur/pixels.h"
#include "srgb-source.h"

int prepare_srgb(MetalContext *r, MetalSurface *s)
{
    uint32_t unit = thufur_srgb_unit(s.format);
    if (!unit) {
        return -1;
    }
    id<MTLTexture> source = sample_texture(s);
    if (unit == 4) {
        if (!s.srgbTexture) {
            s.srgbTexture =
                [source newTextureViewWithPixelFormat:
                            s.format == 15 ? MTLPixelFormatBC1_RGBA_sRGB
                            : s.format == 16 || s.format == 17
                                ? MTLPixelFormatBC2_RGBA_sRGB
                            : s.format == 18 || s.format == 19
                                ? MTLPixelFormatBC3_RGBA_sRGB
                            : s.format == 150 ? MTLPixelFormatBC7_RGBAUnorm_sRGB
                            : s.format == 68  ? MTLPixelFormatRGBA8Unorm_sRGB
                                              : MTLPixelFormatBGRA8Unorm_sRGB];
        }
        return s.srgbTexture ? 0 : -3;
    }
    BOOL luminance = s.format == 12 || s.format == 13 || s.format == 14;
    BOOL luminanceAlpha = s.format == 12 || s.format == 14;
    BOOL alpha = s.format == 32;
    BOOL pair = luminanceAlpha || s.format == 40 || s.format == 84;
    unit = pair                                                          ? 8
           : s.format == 13 || s.format == 88 || s.format == 93 || alpha ? 4
                                                                         : 16;
    MTLPixelFormat format = unit == 4   ? MTLPixelFormatR32Float
                            : unit == 8 ? MTLPixelFormatRG32Float
                                        : MTLPixelFormatRGBA32Float;
    uint32_t kind = s.kind == THUFUR_TEXTURE_3D   ? 2
                    : s.kind == THUFUR_TEXTURE_2D ? 0
                                                  : 1;
    if (!r->srgbPipelines[kind]) {
        if (defer_draw(r)) {
            return -4;
        }
        NSError *error = nil;
        if (!r->srgbLibrary) {
            r->srgbLibrary = builtin_library(r->device, @(srgb_source), "srgb");
        }
        NSString *names[] = {@"srgb_2d", @"srgb_array", @"srgb_3d"};
        id<MTLFunction> function =
            [r->srgbLibrary newFunctionWithName:names[kind]];
        if (function) {
            r->srgbPipelines[kind] = compute_state(r, function, &error);
        }
        if (!r->srgbPipelines[kind]) {
            metal_report(THUFUR_REPORT_ERROR,
                         error.description.UTF8String ?: "allocation failed",
                         "Building the built-in sRGB pipeline failed");
            return -4;
        }
    }
    if (!s.srgbTexture) {
        uint64_t bytes = thufur_texture_size(
            s.width, s.height, s.volume, s.kind, source.mipmapLevelCount, unit);
        int status = reserve_working(r, bytes);
        if (status) {
            return status;
        }
        MTLTextureDescriptor *d = [MTLTextureDescriptor new];
        d.pixelFormat = format;
        d.textureType = source.textureType;
        d.width = s.width;
        d.height = s.height;
        d.depth = kind == 2 ? s.volume : 1;
        d.arrayLength = source.arrayLength;
        d.mipmapLevelCount = source.mipmapLevelCount;
        d.storageMode = MTLStorageModePrivate;
        d.usage = MTLTextureUsageShaderRead | MTLTextureUsageShaderWrite |
                  MTLTextureUsagePixelFormatView;
        s.srgbTexture = [r->device newTextureWithDescriptor:d];
        if (!s.srgbTexture) {
            return -3;
        }
        bytes = s.srgbTexture.allocatedSize;
        status = reserve_working(r, bytes);
        if (status) {
            s.srgbTexture = nil;
            return status;
        }
        s.srgbCopy = add_derived(r, s, 1, s.srgbTexture, bytes);
        MTLTextureSwizzleChannels swizzle = MTLTextureSwizzleChannelsMake(
            alpha ? MTLTextureSwizzleZero : MTLTextureSwizzleRed,
            luminance   ? MTLTextureSwizzleRed
            : unit >= 8 ? MTLTextureSwizzleGreen
                        : MTLTextureSwizzleZero,
            luminance    ? MTLTextureSwizzleRed
            : unit == 16 ? MTLTextureSwizzleBlue
                         : MTLTextureSwizzleZero,
            alpha            ? MTLTextureSwizzleRed
            : luminanceAlpha ? MTLTextureSwizzleGreen
            : unit == 16     ? MTLTextureSwizzleAlpha
                             : MTLTextureSwizzleOne);
        s.srgbTexture = [s.srgbCopy.texture
            newTextureViewWithPixelFormat:format
                              textureType:source.textureType
                                   levels:NSMakeRange(0,
                                                      source.mipmapLevelCount)
                                   slices:NSMakeRange(0, source.arrayLength)
                                  swizzle:swizzle];
        if (!s.srgbTexture) {
            return -3;
        }
    }
    touch_derived(r, s.srgbCopy, nil);
    // Decode current GPU values before filtering, in the same queue order as
    // render/transfer writes. Derived storage is rebuilt after native restore.
    flush_render(r);
    id<MTLCommandBuffer> command = ordered_command(r);
    id<MTLComputeCommandEncoder> compute = [command computeCommandEncoder];
    profile_name(compute, "srgb");
    if (!compute) {
        return -4;
    }
    [compute setComputePipelineState:r->srgbPipelines[kind]];
    [compute setTexture:source atIndex:0];
    uint32_t packing = alpha ? 1 : luminanceAlpha ? 2 : 0;
    [compute setBytes:&packing length:sizeof(packing) atIndex:1];
    for (uint32_t level = 0; level < source.mipmapLevelCount; level++) {
        id<MTLTexture> target = [s.srgbCopy.texture
            newTextureViewWithPixelFormat:format
                              textureType:source.textureType
                                   levels:NSMakeRange(level, 1)
                                   slices:NSMakeRange(0, source.arrayLength)];
        if (!target) {
            [compute endEncoding];
            return -3;
        }
        [compute setTexture:target atIndex:1];
        [compute setBytes:&level length:sizeof(level) atIndex:0];
        [compute dispatchThreads:MTLSizeMake(target.width, target.height,
                                             kind == 2 ? target.depth
                                                       : target.arrayLength)
            threadsPerThreadgroup:MTLSizeMake(8, 8, 1)];
    }
    [compute endEncoding];
    int result = submit_batched(r, command);
    if (!result) {
        touch_derived(r, s.srgbCopy, command);
    }
    return result;
}
