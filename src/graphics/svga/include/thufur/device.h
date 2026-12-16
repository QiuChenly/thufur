#ifndef THUFUR_DEVICE_H
#define THUFUR_DEVICE_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

typedef struct ThufurMipTile {
    uint32_t source_width, source_height, target_width, target_height;
    uint32_t source_y, target_y, rows, source_rows;
    uint32_t source_stride, source_slice_stride, target_stride, output_offset,
        bytes, unit;
} ThufurMipTile;
/* Point/linear footprints in bounded 256-byte-aligned tiles. Invalid
 * dimensions/format/row preserve the disjoint writable output. */
bool thufur_mip_tile(uint32_t width, uint32_t height, uint32_t unit,
                     uint32_t filter, uint32_t y, ThufurMipTile *output);

#define THUFUR_TEXTURE_DIMENSION 16384
#define THUFUR_VIEWPORT_MIN (-32768)
#define THUFUR_VIEWPORT_MAX 32767
#define THUFUR_ALPHA_MIP_LEVELS 15

uint64_t thufur_texture_size(uint32_t width, uint32_t height, uint32_t depth,
                             uint32_t kind, uint32_t levels, uint32_t unit);
uint64_t thufur_compressed_texture_size(uint32_t width, uint32_t height,
                                        uint32_t depth, uint32_t kind,
                                        uint32_t levels, uint32_t format);
uint64_t thufur_depth_texture_size(uint32_t width, uint32_t height,
                                   uint32_t depth, uint32_t kind,
                                   uint32_t format, uint32_t levels);
typedef struct ThufurMipImage {
    uint32_t offset, pitch, width, height, depth, bytes;
} ThufurMipImage;
typedef struct ThufurMipTransferTile {
    uint32_t region[6], tiles;
} ThufurMipTransferTile;
/* An 8 MiB bounded box; tiles == 0 rejects invalid extents/cursors. */
ThufurMipTransferTile thufur_mip_transfer_tile(uint32_t width, uint32_t height,
                                               uint32_t depth, uint32_t unit,
                                               uint32_t alignment,
                                               uint32_t index);
/* Storage mode: 0 texels, 1 NV12, 2 compressed blocks, 3 packed YUV pairs, 4
 * YV12, 5 packed RGB pairs (also allows volume images), 6 byte buffers. */
bool thufur_mip_image(uint32_t width, uint32_t height, uint32_t depth,
                      uint32_t levels, uint32_t subresource, uint32_t faces,
                      uint32_t unit, uint32_t planar, uint32_t pitch,
                      uint32_t align16, ThufurMipImage *output);

typedef struct ThufurVertexSliceInput {
    uint32_t topology, count, instances, maximum, indexed;
} ThufurVertexSliceInput;
typedef struct ThufurVertexSlice {
    uint32_t first, count, instance, instances, primitives, vertices;
} ThufurVertexSlice;
ThufurVertexSlice thufur_vertex_slice(ThufurVertexSliceInput, uint32_t first,
                                      uint32_t instance);

typedef struct ThufurVertexPullFormat {
    uint32_t unit, components, bits, kind, flags;
} ThufurVertexPullFormat;
ThufurVertexPullFormat thufur_vertex_pull_format(uint32_t format);

/* Positive finite width bits and a high-16 mask / low-16 repeat (1..256).
 * An all-zero pattern disables stippling. Boolean antialias uses alpha
 * coverage on single-sample targets. */
typedef struct ThufurLineState {
    uint32_t width, pattern, antialias;
} ThufurLineState;
bool thufur_line_state_valid(ThufurLineState);
bool thufur_line_state_expanded(ThufurLineState);

/* Sprite/scale flags, size/min/max and attenuation A/B/C, retaining float bits.
 * Validation borrows a complete aligned state; all functions are pure. */
typedef struct ThufurPointState {
    uint32_t values[8];
} ThufurPointState;
typedef struct ThufurFogDraw {
    uint32_t mode;
    float start, end, density;
    float matrix[4][4];
} ThufurFogDraw;
ThufurPointState thufur_point_state_defaults(void);
bool thufur_point_state_valid(const ThufurPointState *state);

typedef struct ThufurPointLayout {
    uint32_t count, stride, position, native_position, point_size;
    float viewport[4], clip[4], yflip;
    uint32_t clip_disabled, viewport_index, viewport_count;
    float viewports[16][6];
} ThufurPointLayout;
/* Expand captured point outputs in disjoint native staging before target
 * writes. Offsets/stride are floats; positions receives count float4s. */
bool thufur_point_geometry(const ThufurPointLayout *layout,
                           const ThufurPointState *state,
                           const uint8_t *markers, float *output,
                           float (*positions)[4], float (*coordinates)[4]);

typedef struct ThufurPolygonLayout {
    ThufurPointLayout points;
    uint32_t flat, winding, colors[7];
} ThufurPolygonLayout;
typedef struct ThufurPolygonInfo {
    uint32_t vertices;
} ThufurPolygonInfo;
typedef struct ThufurLineLayout {
    ThufurPolygonLayout polygon;
    ThufurLineState state;
    uint32_t fill[2], cull, last;
} ThufurLineLayout;
typedef struct ThufurLineInfo {
    float positions[2][4], pattern[4];
    float segment[4]; /* Pre-adapter window XY endpoints for alpha coverage. */
    uint32_t face, last;
} ThufurLineInfo;
/* Null output sizes the batch; otherwise capacity vertices, capacity/3 line
 * records and count/3+1 offsets are disjoint writable staging. */
bool thufur_line_geometry(const ThufurLineLayout *, const float planes[6][4],
                          const uint8_t *markers, const float *input,
                          uint32_t capacity, float *output, ThufurLineInfo *,
                          uint32_t *offsets, ThufurPolygonInfo *info);
/* Null output sizes a captured batch. Otherwise capacity vertices, capacity/6
 * coordinates and count/3+1 offsets are disjoint writable staging. info is
 * written on success only; failed expansion may modify staging. */
bool thufur_polygon_geometry(const ThufurPolygonLayout *,
                             const ThufurPointState *, const float planes[6][4],
                             const uint8_t *markers, const float *input,
                             uint32_t capacity, float *output,
                             float (*coordinates)[4], uint32_t *offsets,
                             ThufurPolygonInfo *info);

#endif
