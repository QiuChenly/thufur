#include "internal.h"

static int primitive(MetalPrimitive state, uint32_t original,
                     ThufurFragmentParams *params,
                     const ThufurRasterState *raster,
                     const float (*positions)[4], BOOL last,
                     MetalPipeline *noColor, MetalPrimitiveDraw draw)
{
    for (unsigned pass = 0; pass < (noColor ? 2u : 1u); pass++) {
        MetalPrimitive value = state;
        if (noColor) {
            params->blend[7] = pass + 1;
            value.program = pass ? noColor : state.program;
        }
        params->primitive[0] = original;
        int result = draw(&value, params);
        if (result) {
            return result;
        }
        if (state.type != MTLPrimitiveTypeLine || !last) {
            continue;
        }
        const float *a = positions[0], *b = positions[1];
        if (!(b[3] > 0) ||
            (!raster->clip_disabled && !(b[2] >= 0 && b[2] <= b[3]))) {
            continue;
        }
        float x = floorf(raster->x + (b[0] / b[3] + 1) * .5f * raster->width);
        float y = floorf(raster->y + (1 - b[1] / b[3]) * .5f * raster->height);
        if (!(x >= state.bounds.x && x < state.bounds.x + state.bounds.width &&
              y >= state.bounds.y &&
              y < state.bounds.y + state.bounds.height)) {
            continue;
        }
        value.bounds = (MTLScissorRect){x, y, 1, 1};
        BOOL zero = a[0] / a[3] == b[0] / b[3] && a[1] / a[3] == b[1] / b[3];
        value.type = zero ? MTLPrimitiveTypePoint : MTLPrimitiveTypeLine;
        value.first = state.first + 1;
        value.count = zero ? 1 : 2;
        value.endpoint = zero;
        result = draw(&value, params);
        if (result) {
            return result;
        }
    }
    return 0;
}

static int expanded_lines(MetalPrimitive state, unsigned vertex,
                          const ThufurRasterState *raster,
                          ThufurFragmentParams *params,
                          const MetalGeometry *geometry,
                          id<MTLDepthStencilState> ordinary,
                          id<MTLDepthStencilState> back, MetalPipeline *noColor,
                          MetalPrimitiveDraw draw)
{
    const uint32_t *offsets = geometry->lineOffsets.bytes;
    const ThufurLineInfo *info = geometry->lineInfo.bytes;
    const float zeroPlanes[6][4] = {0};
    state.planes = zeroPlanes;
    state.outputs = geometry->lineOutputs;
    state.cull = MTLCullModeNone;
    BOOL smooth = raster->lines->antialias != 0;
    state.type = smooth ? MTLPrimitiveTypeTriangle : MTLPrimitiveTypeLine;
    state.count = smooth ? 3 : 2;
    for (unsigned line = offsets[vertex / 3]; line < offsets[vertex / 3 + 1];
         line += 3) {
        const ThufurLineInfo *value = info + line / 3;
        state.first = line;
        state.depth = value->face == 2 ? back : ordinary;
        memcpy(params->line, value->pattern, sizeof(params->line));
        params->lineState[0] = raster->lines->pattern & 65535;
        params->lineState[1] = raster->lines->pattern >> 16;
        params->lineState[2] = value->face == 2 ? -1 : 1;
        float width;
        memcpy(&width, &raster->lines->width, sizeof(width));
        params->lineState[3] = smooth ? fminf(fmaxf(1, width), 64) * .5f : 0;
        memcpy(params->lineSegment, value->segment,
               sizeof(params->lineSegment));
        int result = primitive(state, vertex / 3, params, raster,
                               value->positions, value->last, noColor, draw);
        if (result) {
            return result;
        }
    }
    memset(params->lineState, 0, sizeof(params->lineState));
    return 0;
}

static int filled_primitive(MetalPrimitive state, unsigned kind,
                            unsigned vertex, unsigned count,
                            const ThufurRasterState *raster,
                            const float (*positions)[4], double depthScale,
                            ThufurFragmentParams *params,
                            const MetalGeometry *geometry,
                            id<MTLDepthStencilState> ordinary,
                            id<MTLDepthStencilState> back,
                            MetalPipeline *noColor, MetalPrimitiveDraw draw)
{
    BOOL triangle = kind == THUFUR_PRIMITIVE_TRIANGLE;
    BOOL lines = geometry->lineOutputs != nil;
    if (kind >= THUFUR_PRIMITIVE_LINE && lines) {
        return expanded_lines(state, vertex, raster, params, geometry, ordinary,
                              back, noColor, draw);
    }
    BOOL separate = triangle && raster->fill_mode[0] != raster->fill_mode[1];
    BOOL points = triangle && (raster->fill_mode[0] == THUFUR_FILL_POINT ||
                               raster->fill_mode[1] == THUFUR_FILL_POINT);
    BOOL slope = triangle && params->depthBias[0] != 0 &&
                 (raster->fill_mode[0] || raster->fill_mode[1]);
    float bias[2] = {params->depthBias[0], params->depthBias[1]};
    for (unsigned offset = 0; offset < count;
         offset += separate || slope || points || lines ? 3 : count) {
        for (unsigned face = 0; face < (separate ? 2u : 1u); face++) {
            MetalPrimitive value = state;
            if (separate) {
                if (raster->cull_face == 4 || raster->cull_face == face + 2) {
                    continue;
                }
                value.cull = face ? MTLCullModeFront : MTLCullModeBack;
            }
            value.fill = triangle && raster->fill_mode[face] == THUFUR_FILL_LINE
                             ? MTLTriangleFillModeLines
                             : MTLTriangleFillModeFill;
            if (slope) {
                BOOL polygon = raster->fill_mode[face] != THUFUR_FILL_SOLID;
                params->depthBias[0] = polygon ? 0 : bias[0];
                params->depthBias[1] =
                    bias[1] + (polygon
                                   ? bias[0] * thufur_polygon_depth_slope(
                                                   positions[vertex + offset],
                                                   4, raster->width,
                                                   raster->height, depthScale)
                                   : 0);
            }
            int result;
            if (triangle && raster->fill_mode[face] == THUFUR_FILL_LINE &&
                lines) {
                result =
                    expanded_lines(value, vertex + offset, raster, params,
                                   geometry, ordinary, back, noColor, draw);
            } else if (triangle &&
                       raster->fill_mode[face] == THUFUR_FILL_POINT) {
                const uint32_t *offsets = geometry->polygonOffsets.bytes;
                const float (*coordinates)[4] =
                    geometry->polygonCoordinates.bytes;
                unsigned first = offsets[(vertex + offset) / 3],
                         end = offsets[(vertex + offset) / 3 + 1];
                const float zeroPlanes[6][4] = {0};
                value.planes = zeroPlanes;
                value.outputs = geometry->polygonOutputs;
                value.type = MTLPrimitiveTypeTriangle;
                value.count = 6;
                result = 0;
                for (unsigned point = first; !result && point < end;
                     point += 6) {
                    value.first = point;
                    memcpy(params->values + 12, coordinates[point / 6], 16);
                    result = primitive(value, (vertex + offset) / 3, params,
                                       raster, NULL, NO, noColor, draw);
                }
                memset(params->values + 12, 0, 16);
            } else {
                value.type = kind >= THUFUR_PRIMITIVE_LINE
                                 ? MTLPrimitiveTypeLine
                                 : MTLPrimitiveTypeTriangle;
                value.first = vertex + offset;
                value.count = separate || slope || points || lines ? 3 : count;
                result =
                    primitive(value, (vertex + offset) / 3, params, raster,
                              positions ? positions + vertex + offset : NULL,
                              raster->last_pixel, noColor, draw);
            }
            if (result) {
                return result;
            }
        }
    }
    memcpy(params->depthBias, bias, sizeof(bias));
    return 0;
}

int draw_primitives(uint32_t count, uint32_t stride,
                    const ThufurRasterState *raster,
                    const float (*coordinates)[4],
                    id<MTLDepthStencilState> native,
                    id<MTLDepthStencilState> ordinary,
                    id<MTLDepthStencilState> back, BOOL twoSided,
                    ThufurFragmentParams *params, MetalPipeline *program,
                    MetalPipeline *noColor, const float (*positions)[4],
                    double depthScale, const MetalGeometry *geometry,
                    MTLScissorRect bounds, MetalPrimitiveDraw draw)
{
    const uint8_t *primitives = raster->primitive_types;
    MTLCullMode cull = raster->cull_face == 2   ? MTLCullModeFront
                       : raster->cull_face == 3 ? MTLCullModeBack
                                                : MTLCullModeNone;
    MTLWinding winding = raster->front_winding == 2 ? MTLWindingCounterClockwise
                                                    : MTLWindingClockwise;
    MetalPrimitive state = {
        .outputs = geometry->outputs,
        .depth = native,
        .program = program,
        .bounds = bounds,
        .planes = raster->clip_disabled ? NULL : raster->clip_planes,
        .cull = cull,
        .winding = winding};
    params->primitive[1] = 1;
    if (!primitives && !noColor && !raster->viewport_index) {
        return filled_primitive(state, THUFUR_PRIMITIVE_TRIANGLE, 0, count,
                                raster, positions, depthScale, params, geometry,
                                ordinary, back, noColor, draw);
    }
    for (unsigned vertex = 0; vertex < count;) {
        unsigned kind =
            primitives ? primitives[vertex / 3] : THUFUR_PRIMITIVE_TRIANGLE;
        unsigned end = vertex + 3;
        const uint32_t *viewportIndices =
            raster->viewport_index
                ? (const uint32_t *)geometry->outputs.contents +
                      raster->viewport_index - 1
                : NULL;
        while (!noColor && end < count &&
               (!viewportIndices ||
                viewportIndices[(size_t)end * stride] ==
                    viewportIndices[(size_t)vertex * stride]) &&
               kind < THUFUR_PRIMITIVE_LINE &&
               (!primitives || primitives[end / 3] == kind) &&
               (!coordinates ||
                !memcmp(coordinates[end / 3], coordinates[vertex / 3], 16))) {
            end += 3;
        }
        BOOL nontriangle = kind != THUFUR_PRIMITIVE_TRIANGLE;
        if (primitives) {
            state.depth = native && twoSided && nontriangle ? ordinary : native;
            state.winding = nontriangle ? MTLWindingClockwise : winding;
            state.cull = nontriangle ? MTLCullModeNone : cull;
            if (!nontriangle && raster->cull_face == 4) {
                vertex = end;
                continue;
            }
        }
        if (coordinates) {
            memcpy(params->values + 12, coordinates[vertex / 3], 16);
        }
        params->depthBias[2] = !nontriangle;
        params->primitive[1] = kind == THUFUR_PRIMITIVE_POINT ? 2 : 1;
        int result = filled_primitive(
            state, kind, vertex,
            kind >= THUFUR_PRIMITIVE_LINE ? 2 : end - vertex, raster, positions,
            depthScale, params, geometry, ordinary, back, noColor, draw);
        if (result) {
            return result;
        }
        vertex = end;
    }
    return 0;
}
