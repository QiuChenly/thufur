#include "draw-internal.h"
#include "thufur/sm5.h"
#include "statistics-source.h"
#include "query_statistics-source.h"

typedef struct StatisticsDraw {
    uint32_t position, width, input_width, geometry;
    uint32_t source_count, instances, index_offset, index_width;
    uint32_t first, auto_offset, auto_stride, depth_clip, rasterize;
    uint32_t distances[8];
    uint32_t streams, raster_stream, indirect, tessellated, stride;
} StatisticsDraw;
_Static_assert(sizeof(StatisticsDraw) == 104, "GPU statistics parameters");

static id<MTLComputePipelineState> query_statistics_pipeline(MetalContext *,
                                                             NSString *);

int query_statistics_dispatch(MetalContext *r,
                              id<MTLComputeCommandEncoder> compute,
                              id<MTLBuffer> arguments, const uint32_t *groups,
                              const uint32_t *threads)
{
    id<MTLBuffer> statistics = query_statistics_buffer(r);
    if (!statistics) {
        return 0;
    }
    id<MTLComputePipelineState> pipeline =
        query_statistics_pipeline(r, @"thufur_statistics_dispatch");
    if (!pipeline) {
        return -4;
    }
    [compute memoryBarrierWithScope:MTLBarrierScopeBuffers];
    [compute setComputePipelineState:pipeline];
    if (arguments) {
        [compute setBuffer:arguments offset:0 atIndex:0];
    } else {
        [compute setBytes:groups length:12 atIndex:0];
    }
    [compute setBytes:threads length:12 atIndex:1];
    [compute setBuffer:statistics offset:0 atIndex:2];
    [compute dispatchThreads:MTLSizeMake(1, 1, 1)
        threadsPerThreadgroup:MTLSizeMake(1, 1, 1)];
    return 0;
}

int query_statistics_tessellation(MetalContext *r,
                                  id<MTLComputeCommandEncoder> compute,
                                  id<MTLBuffer> counts, NSUInteger offset,
                                  uint32_t patches, uint32_t inputPoints)
{
    id<MTLBuffer> statistics = query_statistics_buffer(r);
    if (!statistics || !patches) {
        return 0;
    }
    id<MTLComputePipelineState> pipeline =
        query_statistics_pipeline(r, @"thufur_statistics_tessellation");
    if (!pipeline) {
        return -4;
    }
    uint32_t input[] = {patches, inputPoints};
    [compute setComputePipelineState:pipeline];
    [compute setBuffer:counts offset:offset atIndex:0];
    [compute setBytes:input length:sizeof(input) atIndex:1];
    [compute setBuffer:statistics offset:0 atIndex:2];
    [compute dispatchThreads:MTLSizeMake(patches, 1, 1)
        threadsPerThreadgroup:MTLSizeMake(
                                  MIN(patches, pipeline.threadExecutionWidth),
                                  1, 1)];
    [compute memoryBarrierWithScope:MTLBarrierScopeBuffers];
    return 0;
}

static id<MTLComputePipelineState> query_statistics_pipeline(MetalContext *r,
                                                             NSString *name)
{
    if (!r->statisticsShader) {
        if (defer_draw(r)) {
            return nil;
        }
        NSString *source = [NSString
            stringWithFormat:
                @"#include <metal_stdlib>\nusing namespace metal;\n%s\n%s\n%s",
                thufur_indirect_header_source(), statistics_source,
                query_statistics_source];
        id<MTLLibrary> library =
            builtin_library(r->device, source, "statistics");
        if (!library) {
            return nil;
        }
        r->statisticsShader = [MetalShader new];
        r->statisticsShader.library = library;
    }
    return compute_pipeline(r, r->statisticsShader, name);
}

int query_statistics_geometry(MetalContext *r, const ThufurGeometryDraw *draw,
                              const MetalFetch *fetch, MetalShader *shader,
                              const ThufurRasterState *raster,
                              id<MTLComputeCommandEncoder> compute,
                              id<MTLBuffer> vertices, id<MTLBuffer> arguments,
                              const ThufurExpansionPlan *plan,
                              uint32_t inputWidth, BOOL geometry,
                              BOOL rasterize, BOOL tessellated,
                              id<MTLBuffer> source)
{
    id<MTLBuffer> statistics = query_statistics_buffer(r);
    if (!statistics) {
        return 0;
    }
    if (!fetch || (rasterize && shader->positionRegister == UINT32_MAX)) {
        return -1;
    }
    id<MTLComputePipelineState> pipeline =
        query_statistics_pipeline(r, @"thufur_pipeline_statistics");
    if (!pipeline) {
        return -4;
    }
    const ThufurVertexFetch *input = draw->fetch;
    MetalStreamBuffer *index =
        (__bridge MetalStreamBuffer *)input->index_buffer;
    MetalStreamBuffer *counter =
        (__bridge MetalStreamBuffer *)draw->auto_buffer;
    StatisticsDraw params = {
        .position = shader->positionRegister,
        .width = plan->width,
        .input_width = inputWidth,
        .geometry = geometry ? shader->geometry[3] : 0,
        .source_count = input->indirect ? 0 : input->count,
        .instances = input->instances,
        .index_offset = input->index_offset,
        .index_width = index ? input->index_width : 0,
        .first = input->first,
        .auto_offset = draw->auto_offset,
        .auto_stride = draw->auto_stride,
        .depth_clip = !raster->clip_disabled,
        .rasterize = rasterize,
        .streams = geometry ? shader->geometryStreams : 1,
        .raster_stream = rasterize ? draw->raster_stream : 0,
        .indirect = input->indirect != NULL,
        .tessellated = tessellated,
        .stride = shader->outputStride,
    };
    memcpy(params.distances, shader->distanceRegisters,
           sizeof(params.distances));
    [compute memoryBarrierWithScope:MTLBarrierScopeBuffers];
    [compute setComputePipelineState:pipeline];
    [compute setBuffer:statistics offset:0 atIndex:0];
    [compute setBuffer:vertices offset:0 atIndex:1];
    [compute setBuffer:fetch->params offset:0 atIndex:2];
    [compute setBuffer:arguments offset:0 atIndex:3];
    [compute setBuffer:index.storage ?: statistics offset:0 atIndex:4];
    [compute setBuffer:counter.filled ?: statistics offset:0 atIndex:5];
    [compute setBytes:&params length:sizeof(params) atIndex:6];
    MetalIndirectDraw *indirect = (__bridge MetalIndirectDraw *)input->indirect;
    [compute setBuffer:indirect.state ?: statistics offset:0 atIndex:7];
    [compute setBuffer:source ?: statistics offset:0 atIndex:8];
    uint32_t threads = MAX(input->count, plan->vertices / plan->width);
    [compute dispatchThreads:MTLSizeMake(threads, 1, 1)
        threadsPerThreadgroup:MTLSizeMake(
                                  MIN(threads, pipeline.threadExecutionWidth),
                                  1, 1)];
    return 0;
}
