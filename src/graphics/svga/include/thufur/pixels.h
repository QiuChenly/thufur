#ifndef THUFUR_PIXELS_H
#define THUFUR_PIXELS_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

/* Clamp one disjoint float4 to the view's range and component defaults. */
bool thufur_sampler_border(uint32_t format, const float input[4],
                           float output[4]);

/* Raw native color storage, excluding integer/depth and expanded formats. */
uint32_t thufur_mip_native_unit(uint32_t format);

uint32_t thufur_texel_unit(uint32_t format);
/* Native shader component type: float=0, uint=1, int=2; channel mask is RGBA.
 */
uint32_t thufur_texel_type(uint32_t format);
uint32_t thufur_texel_channels(uint32_t format);
uint32_t thufur_depth_unit(uint32_t format);
uint32_t thufur_depth_storage_format(uint32_t format);
/* Disjoint tight packed bytes and pitched native planes; unpack preserves the
 * other component and X bits in its initialized output. Stencil selects
 * plane 1. */
bool thufur_depth_native_pack(const void *source, void *output, size_t pitch,
                              uint32_t width, uint32_t height, uint32_t format,
                              uint32_t stencil);
bool thufur_depth_native_unpack(const void *source, void *output, size_t pitch,
                                uint32_t width, uint32_t height,
                                uint32_t format, uint32_t stencil);
uint32_t thufur_color_unit(uint32_t format);
uint32_t thufur_texel_storage_unit(uint32_t format);
uint32_t thufur_render_unit(uint32_t format);
uint32_t thufur_render_scale(uint32_t format);
uint32_t thufur_comparison_precision(uint32_t format);
/* Sampling storage for sRGB: four-byte native views or linear float4 copies.
 * Zero rejects formats without an sRGB interpretation. */
uint32_t thufur_srgb_unit(uint32_t format);
typedef struct ThufurClearColor {
    float rgba[4];
} ThufurClearColor;
/* Expand ARGB, optionally encode RGB to sRGB, preserving linear alpha. */
ThufurClearColor thufur_clear_color(uint32_t argb, uint32_t srgb);
/* In-place X1 alpha normalization or ARGB4444 <-> Metal ABGR4 bit rotation. */
bool thufur_pixels_native16(void *pixels, size_t bytes, uint32_t format,
                            uint32_t upload);
/* Expand into four native 32-bit components; their type follows texel_type. */
bool thufur_texel_expand(const unsigned char *source, uint32_t texels,
                         uint32_t format, void *output);

uint32_t thufur_compressed_unit(uint32_t format);

/* Set XRGB alpha bytes to 255 in borrowed writable storage; preserve RGB.
 * No alignment requirement. Null or non-pixel lengths fail without writes. */
bool thufur_pixels_opaque(void *pixels, size_t bytes);

/* Widen D16 or encoded D15/D24 readback into packed u32 values. D24 uses exact
 * depth24/2^24 float32 storage; returned depth24 occupies bits 8..31.
 * D15 uses depth15/2^15 and returns depth15 << 1. bits is 15, 16 or 24;
 * source borrows stride*height bytes (width*2 for D16, width*4 otherwise per
 * row). Output borrows width*height aligned u32 words. Inputs/outputs are
 * disjoint; dimensions in [1,16384]. Row padding is not read or referenced and
 * need not be initialized. */
bool thufur_depth_unpack(const void *source, size_t stride, uint32_t width,
                         uint32_t height, uint32_t bits, uint32_t *output);

/* Pack u32 depth values into D16 or encoded D15/D24/D32 staging, ignoring
 * stencil. bits is 15, 16, 24 or 32. Same bounds as unpack; invalid D15/D16
 * words preserve output. */
bool thufur_depth_pack(const uint32_t *source, void *output, size_t stride,
                       uint32_t width, uint32_t height, uint32_t bits);

/* D32 comparison-class encoding retains raw uploaded words until a depth
 * write. Unpack merges bounded native float rows with initialized raw words,
 * and rejects invalid codes before changing any word. */
float thufur_depth32_encode(uint32_t word);
uint32_t thufur_depth32_quantize(float value, uint32_t ceiling);
bool thufur_depth32_unpack(const void *source, size_t stride, uint32_t width,
                           uint32_t height, uint32_t *words);

#endif
