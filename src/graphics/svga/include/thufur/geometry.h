#ifndef THUFUR_GEOMETRY_H
#define THUFUR_GEOMETRY_H

#include "thufur/shader.h"

/* Borrowed, aligned inputs and disjoint outputs; no allocation crosses the ABI.
 * Array extents are part of the call contract. Invalid pointers must be null.
 * Optional primitive markers borrow count/3 kinds from the raster API. */

/* Borrow three native clip positions, stride floats apart. scale maps NDC Z
 * to window depth. Degenerate/nonfinite geometry returns zero. */
float thufur_polygon_depth_slope(const float *vertices, uint32_t stride,
                                 uint32_t width, uint32_t height, double scale);
/* Borrow initialized staging output[count*stride], offsets[16][4], wrap[16]
 * and optional points[count/3]. Failed calls may change staging only. */
bool thufur_geometry_wrap(float *output, uint32_t count, uint32_t stride,
                          const uint32_t offsets[16][4],
                          const uint32_t wrap[16], const uint8_t *points);

/* Batch float4 attribute reordering with missing inputs initialized to
 * (0,0,0,1). Aligned borrowed arrays, output disjoint from every input.
 * input_slots[32] identifies the first inputs columns by usage*16+index. Source
 * and output cover vertices*inputs*4 and vertices*attributes*4 floats; vertices
 * in [1,65535], inputs in [1,32], attributes <=32. Rejection preserves output.
 */
bool thufur_vertex_pack_attributes(const float *source, uint32_t vertices,
                                   uint32_t inputs,
                                   const uint32_t input_slots[32],
                                   const uint32_t *slots, uint32_t attributes,
                                   float *output);

enum {
    THUFUR_EXPANSION_ATTRIBUTES,
    THUFUR_EXPANSION_FETCH,
    THUFUR_EXPANSION_PRIMITIVES
};
typedef struct ThufurExpansionInput {
    uint32_t vertices, step, input, output, maximum;
    uint32_t attribute_bytes, vertex_bytes, output_bytes, source;
    uint32_t instances;
    uint32_t source_stride, output_stride; /* Raw vertex bytes. */
} ThufurExpansionInput;
typedef struct ThufurExpansionPlan {
    uint32_t primitives, width, emitted, vertices;
    uint64_t bytes;
    uint32_t invocations;
} ThufurExpansionPlan;
typedef struct ThufurExpansionResult {
    const char *reason;
    ThufurExpansionPlan plan;
} ThufurExpansionResult;
ThufurExpansionResult thufur_geometry_expansion(ThufurExpansionInput);
typedef struct ThufurLegacyExpansionResult {
    const char *reason;
    uint32_t count;
    uint64_t bytes;
} ThufurLegacyExpansionResult;
ThufurLegacyExpansionResult thufur_geometry_legacy(ThufurExpansionPlan,
                                                   uint32_t stride);

#endif
