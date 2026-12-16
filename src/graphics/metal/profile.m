#include "internal.h"

BOOL metal_profiling;

uint64_t thread_ns(void)
{
    struct timespec t;
    clock_gettime(CLOCK_THREAD_CPUTIME_ID, &t);
    return (uint64_t)t.tv_sec * 1000000000 + t.tv_nsec;
}

/* Read only at existing completion boundaries; profiling never drains work. */
void profile_gpu(id<MTLCommandBuffer> command)
{
    fprintf(
        stderr,
        "thufur_metal gpu observed_ns=%llu start_ns=%llu end_ns=%llu status=%lu error=%u\n",
        (unsigned long long)clock_gettime_nsec_np(CLOCK_UPTIME_RAW),
        (unsigned long long)(command.GPUStartTime * 1e9),
        (unsigned long long)(command.GPUEndTime * 1e9),
        (unsigned long)command.status, command.error != nil);
}

void profile_draw(MetalContext *r, uint64_t started, uint64_t cpu,
                  BOOL geometry, int result)
{
    if (!r || !r->profile) {
        return;
    }
    uint64_t ended = now_ns(), used = thread_ns() - cpu;
    fprintf(
        stderr,
        "thufur_metal draw start_ns=%llu elapsed_ns=%llu cpu_ns=%llu geometry=%u result=%d render_passes=%llu commands=%llu wait_ns=%llu pipeline_hits=%llu pipeline_misses=%llu pipeline_evictions=%llu table_hits=%llu table_misses=%llu\n",
        started, ended - started, used, geometry, result, r->renderPasses,
        r->commands, r->profileWaitNs, r->pipelineHits, r->pipelineMisses,
        r->pipelineEvictions, r->tableHits, r->tableMisses);
}

/* Names a draw pass after its first target and draw count so a Metal System
 * Trace attributes GPU time to passes. */
void profile_label(MetalContext *r, id<MTLRenderCommandEncoder> encoder,
                   MTLRenderPassDescriptor *pass, NSUInteger draws)
{
    if (!r->profile && !metal_encoder_status) {
        return;
    }
    id<MTLTexture> target =
        pass.colorAttachments[0].texture ?: pass.depthAttachment.texture;
    encoder.label = [NSString
        stringWithFormat:@"draws=%lu %lux%lu format=%lu samples=%lu targets=%u",
                         (unsigned long)draws, (unsigned long)target.width,
                         (unsigned long)target.height,
                         (unsigned long)target.pixelFormat,
                         (unsigned long)target.sampleCount,
                         (unsigned)(pass.colorAttachments[1].texture ? 2 : 1)];
}
