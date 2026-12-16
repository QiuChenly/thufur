#ifndef THUFUR_SVGA3D_MULTISAMPLE_H
#define THUFUR_SVGA3D_MULTISAMPLE_H
#include <stddef.h>
#include <stdint.h>

/* Native multisample storage in the shared resource namespace. Counts are a
 * bitset (bit N permits N samples). One 2D level and up to 2048 layers.
 * This host contract does not advertise a guest capability. */
typedef struct ThufurSVGAMultisample {
    uint32_t size;
    uint32_t (*counts)(void *, uint32_t format);
    int (*define)(void *, uint32_t sid, uint32_t width, uint32_t height,
                  uint32_t format, uint32_t samples, uint32_t layers);
    /* Whole rows in one layer, tightly packed in native format and
     * pixel-major/sample-minor order. Other rows survive a write.
     * Transfer joins prior GPU use; write is exactly zero or one. */
    int (*transfer)(void *, uint32_t sid, uint32_t layer, uint32_t first_row,
                    uint32_t rows, void *, size_t bytes, uint32_t write);
    /* Whole subresources with equal dimensions/samples and one format family.
     * Cross-plane D16/color is exact; D32F imports canonicalize non-depth
     * patterns to positive zero. D32S8's undefined X24 reads as zero. */
    int (*copy)(void *, uint32_t source, uint32_t source_layer, uint32_t target,
                uint32_t target_layer);
    /* Typed color resolve to one single-sample target mip/layer. The format
     * selects the interpretation, including linear-space sRGB averaging. */
    int (*resolve)(void *, uint32_t source, uint32_t source_layer,
                   uint32_t target, uint32_t target_layer,
                   uint32_t target_level, uint32_t format);
} ThufurSVGAMultisample;
#endif
