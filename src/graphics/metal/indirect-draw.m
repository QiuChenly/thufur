#include "draw-internal.h"

@implementation MetalIndirectDraw
@end

int sm5_indirect_draw(void *opaque, const ThufurIndirectDrawInput *input,
                      ThufurIndirectDrawPlan *output)
{
    @autoreleasepool {
        MetalContext *r = (__bridge MetalContext *)opaque;
        if (!r || !input || !output || !input->arguments ||
            input->indexed > 1) {
            return -1;
        }
        @synchronized(context_lock(r)) {
            MetalStreamBuffer *source =
                (__bridge MetalStreamBuffer *)input->arguments;
            MetalStreamBuffer *index =
                (__bridge MetalStreamBuffer *)input->indices;
            uint32_t words = input->indexed ? 5 : 4;
            if (input->argument_offset % 4 ||
                (uint64_t)input->argument_offset + words * 4 >
                    source.storage.length ||
                (input->indexed && input->index_width != 2 &&
                 input->index_width != 4)) {
                return -1;
            }
            uint32_t topology = input->topology;
            ThufurPatchTopology patch = thufur_patch_topology(topology);
            uint32_t width = patch.points
                                 ?: topology == 2                ? 1
                                : topology == 3 || topology == 4 ? 2
                                : topology == 1 || topology == 5 ? 3
                                : topology == 7 || topology == 8 ? 4
                                                                 : 6;
            uint32_t control[] = {input->index_offset,
                                  input->index_width,
                                  (uint32_t)index.storage.length,
                                  input->indexed,
                                  index != nil,
                                  UINT32_MAX / width};
            id<MTLComputePipelineState> count =
                indirect_pipeline(r, @"thufur_draw_arguments");
            if (!count) {
                return -4;
            }
            MetalIndirectDraw *draw = [MetalIndirectDraw new];
            draw.state = working_buffer(r, sizeof(MetalIndirectState),
                                        MTLResourceStorageModePrivate);
            id<MTLBuffer> proof =
                working_buffer(r, 16, MTLResourceStorageModeShared);
            if (!draw.state || !proof) {
                return -3;
            }
            flush_render(r);
            id<MTLCommandBuffer> command = ordered_command(r);
            id<MTLComputeCommandEncoder> compute =
                [command computeCommandEncoder];
            profile_name(compute, "indirect-draw");
            if (!compute) {
                return -4;
            }
            [compute setComputePipelineState:count];
            [compute setBuffer:source.storage
                        offset:input->argument_offset
                       atIndex:0];
            [compute setBuffer:index.storage ?: draw.state offset:0 atIndex:1];
            [compute setBuffer:draw.state offset:0 atIndex:2];
            [compute setBuffer:proof offset:0 atIndex:3];
            [compute setBytes:control length:sizeof(control) atIndex:4];
            [compute setBytes:&topology length:4 atIndex:5];
            [compute
                 dispatchThreadgroups:MTLSizeMake(1, 1, 1)
                threadsPerThreadgroup:
                    MTLSizeMake(MIN(256u, count.maxTotalThreadsPerThreadgroup),
                                1, 1)];
            [compute endEncoding];
            int result = finish(r, command);
            if (result) {
                return result;
            }
            const uint32_t *admission = proof.contents;
            if (admission[0]) {
                return admission[0] == 2 ? -5 : -1;
            }
            *output = (ThufurIndirectDrawPlan){.topology = topology == 4   ? 3
                                                           : topology == 5 ? 1
                                                           : topology == 8 ? 7
                                                           : topology == 10
                                                               ? 9
                                                               : topology};
            if (!admission[1]) {
                return 0;
            }
            output->vertices = admission[1] * width;
            draw.primitives = admission[2];
            draw.indices = index.storage;
            draw.parameters = [NSData dataWithBytes:control
                                             length:sizeof(control)];
            output->handle = (__bridge_retained void *)draw;
            return 0;
        }
    }
}
