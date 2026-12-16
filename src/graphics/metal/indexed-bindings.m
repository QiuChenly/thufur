#include "dx-bindings.h"

static unsigned shape_kind(unsigned dimension)
{
    switch (dimension) {
    case 4:
        return THUFUR_TEXTURE_2D_MS;
    case 5:
        return 4;
    case 6:
        return 3;
    case 7:
    case 8:
        return 5;
    case 9:
        return THUFUR_TEXTURE_2D_MS_ARRAY;
    case 10:
        return THUFUR_TEXTURE_CUBE_ARRAY;
    default:
        return 2;
    }
}

static bool filtered(MetalShader *shader, unsigned bit)
{
    unsigned dimension = bit / 3 + 1;
    return bit % 3 == 0 && dimension != 1 && dimension != 4 && dimension != 9 &&
           shader->dxResources[0] >> 16;
}

unsigned dx_indexed_handles(MetalShader *shader)
{
    unsigned count = 0;
    for (unsigned bit = 0; bit < 30; bit++) {
        if (shader->indexedShapes & (1u << bit)) {
            count += 128 * (1 + filtered(shader, bit));
        }
    }
    return count;
}

static bool fits(const ThufurDXResourceView *view, MetalSurface *image,
                 unsigned dimension, unsigned type)
{
    if (view->texture == UINT32_MAX ||
        thufur_texel_type(image.format) != type ||
        ((dimension == 1) != (view->dimension == 1)) ||
        ((dimension == 2 || dimension == 7) != (view->dimension == 2)) ||
        ((dimension == 5) != (view->dimension == 4)) ||
        ((dimension == 4 || dimension == 9) != (image.samples > 1))) {
        return false;
    }
    if ((dimension == 2 || dimension == 3 || dimension == 4) &&
        view->range.layers != 1) {
        return false;
    }
    if (dimension == 6 || dimension == 10) {
        return image.width == image.height && !(view->range.first_layer % 6) &&
               (dimension == 6 ? view->range.layers == 6
                               : !(view->range.layers % 6));
    }
    return true;
}

int dx_encode_indexed(MetalContext *r, MetalDXBindings *bindings,
                      NSArray<MetalSurface *> *images, MTLResourceID *ids,
                      DXResourceParams *params,
                      NSMutableOrderedSet<id<MTLResource>> *resident)
{
    MetalShader *shader = bindings.shader;
    unsigned next = 0;
    for (unsigned bit = 0; bit < 30; bit++) {
        if (!(shader->indexedShapes & (1u << bit))) {
            continue;
        }
        unsigned dimension = bit / 3 + 1, type = bit % 3;
        unsigned kind = shape_kind(dimension);
        bool coverage = filtered(shader, bit);
        MetalSurface *empty = unbound_texture(r, kind, type);
        if (!empty) {
            return -3;
        }
        for (unsigned slot = 0; slot < 128; slot++) {
            const ThufurDXResourceView *view = &bindings->views[slot];
            MetalSurface *image = images[slot];
            bool valid = fits(view, image, dimension, type);
            MetalSurface *selected = empty;
            if (valid) {
                ThufurTextureView whole = {
                    0, sample_texture(image).mipmapLevelCount, 0,
                    thufur_texture_layers(image.kind, image.volume)};
                selected = sampling_view(image, kind, whole, 0);
                if (!selected) {
                    return -3;
                }
                params[slot].reserved |= 1u << bit;
            }
            id<MTLTexture> texture = valid && (view->flags & 1)
                                         ? selected.srgbTexture
                                         : sample_texture(selected);
            if (!texture) {
                return -3;
            }
            ids[next + slot] = texture.gpuResourceID;
            [resident addObject:texture];
            if (coverage) {
                id<MTLTexture> mask =
                    selected.borderMask ?: sample_texture(selected);
                if (mask.textureType == MTLTextureTypeCube) {
                    mask = [mask
                        newTextureViewWithPixelFormat:mask.pixelFormat
                                          textureType:MTLTextureType2DArray
                                               levels:NSMakeRange(
                                                          0,
                                                          mask.mipmapLevelCount)
                                               slices:NSMakeRange(0, 6)];
                }
                if (!mask) {
                    return -3;
                }
                ids[next + 128 + slot] = mask.gpuResourceID;
                [resident addObject:mask];
            }
        }
        next += 128 * (1 + coverage);
    }
    return 0;
}
