#include "internal.h"
#include "thufur/pixels.h"

int multisample_clear(MetalContext *r, MetalSurface *s, uint32_t first,
                      uint32_t count, const void *pixel,
                      const ThufurClearRect *rects, uint32_t rectangle_count)
{
    if (r->failed || multisample_library(r)) {
        return -4;
    }
    id<MTLTexture> color = multisample_color(s);
    if (!color) {
        return -3;
    }
    /* Clear and row-upload programs share the write cache, with disjoint keys.
     */
    NSNumber *key = @(1ULL << 32 | color.pixelFormat | s.samples << 16);
    id<MTLRenderPipelineState> pipeline = r->multisampleWrites[key];
    if (!pipeline) {
        MTLRenderPipelineDescriptor *d = [MTLRenderPipelineDescriptor new];
        d.vertexFunction =
            [r->multisampleLibrary newFunctionWithName:@"multisample_vertex"];
        d.fragmentFunction = [r->multisampleLibrary
            newFunctionWithName:@"multisample_color_clear"];
        d.colorAttachments[0].pixelFormat = color.pixelFormat;
        d.rasterSampleCount = s.samples;
        NSError *error = nil;
        pipeline = render_pipeline(r, d, &error);
        if (!pipeline) {
            return -4;
        }
        r->multisampleWrites[key] = pipeline;
    }
    uint32_t unit = thufur_render_unit(s.format), words[4] = {0};
    memcpy(words, pixel, unit);
    MTLRenderPassDescriptor *pass =
        [MTLRenderPassDescriptor renderPassDescriptor];
    multisample_positions(r, pass, s.samples, YES);
    pass.colorAttachments[0].texture = color;
    pass.colorAttachments[0].loadAction = MTLLoadActionLoad;
    pass.colorAttachments[0].storeAction = MTLStoreActionStore;
    id<MTLCommandBuffer> command = operation_command(r);
    for (uint32_t layer = first; layer < first + count; layer++) {
        pass.colorAttachments[0].slice = layer;
        id<MTLRenderCommandEncoder> encoder =
            [command renderCommandEncoderWithDescriptor:pass];
        if (!encoder) {
            return -4;
        }
        [encoder setRenderPipelineState:pipeline];
        [encoder setFragmentBytes:words length:sizeof(words) atIndex:0];
        for (unsigned i = 0; i < rectangle_count; i++) {
            ThufurClearRect rect = rects[i];
            [encoder setScissorRect:(MTLScissorRect){rect.x, rect.y, rect.width,
                                                     rect.height}];
            [encoder drawPrimitives:MTLPrimitiveTypeTriangle
                        vertexStart:0
                        vertexCount:3];
        }
        [encoder endEncoding];
    }
    int result = submit_batched(r, command);
    if (!result) {
        discard_derived(r, s);
    }
    return result;
}
