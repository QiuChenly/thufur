#ifndef THUFUR_SVGA3D_SAMPLERS_H
#define THUFUR_SVGA3D_SAMPLERS_H
#include <math.h>
#include <stdint.h>

/* Legacy wire slots 0..15 are pixel samplers; 16..19 are VS3 samplers. */
#define THUFUR_PIXEL_SAMPLERS 16
#define THUFUR_VERTEX_SAMPLER THUFUR_PIXEL_SAMPLERS
#define THUFUR_VERTEX_SAMPLERS 4
#define THUFUR_SAMPLERS (THUFUR_VERTEX_SAMPLER + THUFUR_VERTEX_SAMPLERS)

typedef struct ThufurTextureView {
    uint32_t first_level, levels, first_layer, layers;
} ThufurTextureView;

/* One unit's sampling state for a draw, including its typed image view.
 * Units address and filter independently, also as aliases of one image.
 * Addresses are SVGA3D's 1..6 (1=wrap, 3=clamp, 4=border); MIN is 0=none,
 * 1=nearest, 2=linear or 3=anisotropic, MAG 1..3 and MIP 0=none, 1=point or
 * 2=linear. Anisotropic MAG uses linear reconstruction for subtexel
 * footprints; only MIN enables native anisotropy, preserving independent
 * MIN/MAG modes. */
typedef struct ThufurSamplerState {
    uint32_t u, v, mip, min, mag;
    float lod_bias;
    uint32_t mip_base, anisotropy;
    uint32_t border;
    float gamma;
    uint32_t w;
    ThufurTextureView view;
    /* DX comparison: 0 off, else D3D comparison function 1-8; bit 4 clamps
     * the reference to [0, 1] for normalized formats. */
    uint32_t compare;
    float min_lod, max_lod;
    uint32_t buffer_elements; /* Zero for image resources. */
    uint32_t view_format; /* Native color interpretation; zero keeps storage. */
} ThufurSamplerState;

static inline int thufur_sampler_srgb(const ThufurSamplerState *s)
{
    return s->gamma == 2.2f;
}

#endif
