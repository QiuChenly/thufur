#include "draw-internal.h"
#include "thufur/pixels.h"

static NSNumber *lease_key(uint32_t context, uint32_t slot)
{
    return @((uint64_t)context * THUFUR_EXT_PIPELINE_SLOTS + slot);
}

int draw_prepare_pipeline(MetalDraw *s)
{
    const ThufurGeometryDraw *draw = s->expansion;
    if (!draw || !draw->fetch ||
        (!s->r->preparing && !s->r->selectedPreparation)) {
        return -1;
    }
    s->pulled = draw_uses_pulling(s);
    BOOL legacy = draw_legacy_expansion(s);
    if (!s->pulled) {
        if (shader_transform(s->r, s->vs)) {
            return -4;
        }
        NSString *vertex[] = {@"thufur_registers", @"thufur_geometry_gather",
                              @"thufur_transform_auto"};
        for (unsigned i = 0; i < 3; i++) {
            if (!compute_pipeline(s->r, s->vs, vertex[i])) {
                return -4;
            }
        }
        if (s->hull) {
            NSString *hull[] = {@"thufur_hull_gather", @"thufur_tessellate",
                                @"thufur_tess_prefix"};
            for (unsigned i = 0; i < sizeof(hull) / sizeof(*hull); i++) {
                if (!compute_pipeline(s->r, s->hull, hull[i])) {
                    return -4;
                }
            }
            if ((!s->hull->tessellation.control_phase &&
                 !compute_pipeline(s->r, s->hull, @"thufur_hull_copy")) ||
                !compute_pipeline(s->r, s->domain, @"thufur_domain") ||
                !compute_pipeline(s->r, s->domain, @"thufur_domain_indices") ||
                !compute_pipeline(s->r, s->domain, @"thufur_domain_compact") ||
                !compute_pipeline(s->r, s->domain, @"thufur_domain_pack")) {
                return -4;
            }
            if (!s->gs && draw->rasterize) {
                uint32_t width = s->hull->tessellation.output == 1   ? 1
                                 : s->hull->tessellation.output == 2 ? 2
                                                                     : 3;
                if (!compute_pipeline(
                        s->r, s->domain,
                        [NSString
                            stringWithFormat:@"thufur_domain%u_%@", width,
                                             legacy ? @"legacy" : @"raster"])) {
                    return -4;
                }
                if (width == 3 && !legacy &&
                    !compute_pipeline(s->r, s->domain,
                                      @"thufur_domain3_legacy")) {
                    return -4;
                }
            }
            for (uint32_t i = 0; i < s->hull->tessellation.phases; i++) {
                if (!compute_pipeline(
                        s->r, s->hull,
                        [NSString stringWithFormat:@"thufur_hull_%u", i])) {
                    return -4;
                }
            }
        }
        if (s->gs) {
            NSString *geometry[] = {@"thufur_geometry",
                                    @"thufur_geometry_count",
                                    @"thufur_geometry_prefix",
                                    @"thufur_geometry_compact",
                                    legacy ? @"thufur_geometry_legacy"
                                           : @"thufur_geometry_raster",
                                    s->hull ? @"thufur_geometry_tessellation"
                                            : @"thufur_geometry_fetch"};
            for (unsigned i = 0; i < sizeof(geometry) / sizeof(*geometry);
                 i++) {
                if (i == 4 && (!draw->rasterize || !s->gs->outputBytes)) {
                    continue;
                }
                if (!compute_pipeline(s->r, s->gs, geometry[i])) {
                    return -4;
                }
            }
        } else if (!s->hull && draw->rasterize &&
                   !compute_pipeline(s->r, s->vs,
                                     legacy ? @"thufur_vertex_list_legacy"
                                            : @"thufur_vertex_list")) {
            return -4;
        }
    }
    if (!draw->rasterize || s->empty) {
        return 0;
    }
    s->vs = s->gs ?: s->domain ?: s->vs;
    s->retained = !s->pulled || s->raster->flat;
    uint32_t output = s->gs     ? s->gs->geometry[1]
                      : s->hull ? s->hull->tessellation.output
                                : 0;
    uint32_t width = !s->vs->layerOutput ? 0
                     : output == 1       ? 1
                     : s->gs             ? (output == 3 ? 2 : 3)
                     : output == 2       ? 2
                                         : 3;
    return draw_prepare_programs(s, width, legacy && s->vs->layerOutput);
}

static int begin(void *opaque, const ThufurPipelineLease *lease)
{
    MetalContext *r = (__bridge MetalContext *)opaque;
    context_join(r);
    if (!r || !lease || lease->context >= THUFUR_EXT_MAX_CONTEXTS ||
        lease->slot >= THUFUR_EXT_PIPELINE_SLOTS ||
        lease->kind < THUFUR_EXT_PIPELINE_DRAW ||
        lease->kind > THUFUR_EXT_PIPELINE_DISPATCH_INDIRECT) {
        return -1;
    }
    if (r->preparing) {
        ThufurPipelineLease previous = r->preparing.lease;
        return !memcmp(&previous, lease, sizeof(*lease)) ? 0 : -1;
    }
    if (r->failed || r.job || r->selectedPreparation) {
        return -4;
    }
    MetalPreparation *preparation = [MetalPreparation new];
    preparation.lease = *lease;
    preparation.pipelines = [NSMutableDictionary dictionary];
    preparation.computes = [NSMutableDictionary dictionary];
    r->preparing = preparation;
    return 0;
}

static int end(void *opaque, uint32_t accept)
{
    MetalContext *r = (__bridge MetalContext *)opaque;
    context_join(r);
    if (!r || !r->preparing || accept > 1 || r.job) {
        return -1;
    }
    MetalPreparation *preparation = r->preparing;
    r->preparing = nil;
    if (accept) {
        r->preparations[lease_key(preparation.lease.context,
                                  preparation.lease.slot)] = preparation;
    }
    return 0;
}

static void release(void *opaque, uint32_t context, uint32_t slot)
{
    MetalContext *r = (__bridge MetalContext *)opaque;
    context_join(r);
    if (!r || context >= THUFUR_EXT_MAX_CONTEXTS) {
        return;
    }
    if (slot < THUFUR_EXT_PIPELINE_SLOTS) {
        [r->preparations removeObjectForKey:lease_key(context, slot)];
    } else if (slot == UINT32_MAX) {
        for (NSNumber *key in r->preparations.allKeys) {
            if (r->preparations[key].lease.context == context) {
                [r->preparations removeObjectForKey:key];
            }
        }
    }
}

/* Queued draws keep the selection that preceded them. */
static void draw_select(MetalContext *r, MetalPreparation *selected)
{
    if (atomic_load(&r->drawQueued)) {
        draw_queue_add(r, ^{
          r->selectedPreparation = selected;
        });
    } else {
        r->selectedPreparation = selected;
    }
}

static int select_pipeline(void *opaque, uint32_t context, uint32_t slot)
{
    MetalContext *r = (__bridge MetalContext *)opaque;
    if (!r) {
        return -1;
    }
    if (context == UINT32_MAX && slot == UINT32_MAX) {
        draw_select(r, nil);
        return 0;
    }
    if (context >= THUFUR_EXT_MAX_CONTEXTS ||
        slot >= THUFUR_EXT_PIPELINE_SLOTS || r->preparing ||
        !r->preparations[lease_key(context, slot)]) {
        metal_report(THUFUR_REPORT_ERROR, NULL,
                     "Selecting prepared pipeline %u of context %u failed "
                     "(preparing %u, %lu leases)",
                     slot, context, r->preparing != nil,
                     (unsigned long)r->preparations.count);
        return -1;
    }
    draw_select(r, r->preparations[lease_key(context, slot)]);
    return 0;
}

static int compute(void *opaque, void *handle, void (*notify)(void *),
                   void *user)
{
    MetalContext *r = (__bridge MetalContext *)opaque;
    context_join(r);
    MetalShader *shader = (__bridge MetalShader *)handle;
    if (!r || !shader || !r->preparing || !notify || r.job) {
        return -1;
    }
    r->probeDraw = YES;
    r->deferredDraw = NO;
    id<MTLComputePipelineState> state =
        compute_pipeline(r, shader, @"thufur_compute");
    r->probeDraw = NO;
    if (!r->deferredDraw) {
        return state ? 0 : -4;
    }
    r->deferredDraw = NO;
    MetalJob *job = [MetalJob new];
    job->done = dispatch_group_create();
    job->pressure = [NSCondition new];
    job->notify = notify;
    job->user = user;
    r.job = job;
    dispatch_group_async(job->done, r->workQueue, ^{
      @autoreleasepool {
          job->result = compute_pipeline(r, shader, @"thufur_compute") ? 0 : -4;
      }
    });
    dispatch_async(r->workQueue, ^{
      notify(user);
    });
    return 1;
}

static BOOL color_format(uint32_t value)
{
    if (value == MTLPixelFormatInvalid ||
        value == MTLPixelFormatBGRA8Unorm_sRGB ||
        value == MTLPixelFormatRGBA8Unorm_sRGB) {
        return YES;
    }
    for (uint32_t format = 1; format <= 150; format++) {
        if (thufur_render_unit(format) &&
            native_color_format(format) == value) {
            return YES;
        }
    }
    return NO;
}

static BOOL recipe_valid(MetalContext *r, const MetalPipelineRecipe *p)
{
    const uint32_t booleans[] = {p->alpha,
                                 p->depth32,
                                 p->flat,
                                 p->generatedDepth,
                                 p->targets,
                                 p->supersample,
                                 p->statistics,
                                 p->blend[THUFUR_BLEND_ENABLE],
                                 p->blend[THUFUR_BLEND_SEPARATE]};
    for (unsigned i = 0; i < sizeof(booleans) / sizeof(*booleans); i++) {
        if (booleans[i] > 1) {
            return NO;
        }
    }
    /* Draw admission gives modes up to 7, the forced sample counts' among
     * them, and none is 4. */
    if (!color_format(p->colorFormat) || p->componentType > 2 ||
        p->retained > 2 || p->blendMode > 7 || p->blendMode == 4 ||
        p->primitiveWidth > 3 ||
        (p->samples != 1 && p->samples != 2 && p->samples != 4 &&
         p->samples != 8) ||
        ![r->device supportsTextureSampleCount:p->samples]) {
        return NO;
    }
    if ((p->depthFormat != MTLPixelFormatInvalid &&
         p->depthFormat != MTLPixelFormatDepth16Unorm &&
         p->depthFormat != MTLPixelFormatDepth32Float) ||
        (p->stencilFormat != MTLPixelFormatInvalid &&
         p->stencilFormat != MTLPixelFormatStencil8) ||
        p->blend[THUFUR_BLEND_WRITE_MASK] > 15) {
        return NO;
    }
    const unsigned factors[] = {THUFUR_BLEND_SRC, THUFUR_BLEND_DST,
                                THUFUR_BLEND_SRC_ALPHA, THUFUR_BLEND_DST_ALPHA};
    for (unsigned i = 0; i < 4; i++) {
        if (p->blend[factors[i]] < 1 || p->blend[factors[i]] > 19) {
            return NO;
        }
    }
    if (p->blend[THUFUR_BLEND_EQUATION] < 1 ||
        p->blend[THUFUR_BLEND_EQUATION] > 5 ||
        p->blend[THUFUR_BLEND_EQUATION_ALPHA] < 1 ||
        p->blend[THUFUR_BLEND_EQUATION_ALPHA] > 5) {
        return NO;
    }
    for (unsigned i = 0; i < THUFUR_COLOR_TARGETS; i++) {
        if (!color_format(p->targetFormats[i]) || p->targetMasks[i] > 15 ||
            (!p->targets && (p->targetFormats[i] || p->targetMasks[i]))) {
            return NO;
        }
    }
    return YES;
}

static MetalShader *shader_state(MetalContext *r, MetalShader *shader,
                                 ThufurStateStream *f)
{
    uint32_t bytes = f->loading ? (uint32_t)thufur_state_get(f, 4)
                                : (uint32_t)shader.definition.length;
    uint32_t stream =
        f->loading ? (uint32_t)thufur_state_get(f, 4) : shader->rasterStream;
    if (bytes < 12 || stream >= 4) {
        f->error = -EINVAL;
        return nil;
    }
    if (!f->loading) {
        thufur_state_put(f, bytes, 4);
        thufur_state_put(f, stream, 4);
        thufur_state_write(f, shader.definition.bytes, bytes);
        return shader;
    }
    NSMutableData *definition = [NSMutableData dataWithLength:bytes];
    if (!definition ||
        thufur_state_read(f, definition.mutableBytes, bytes) != bytes) {
        f->error = f->error ?: -ENOMEM;
        return nil;
    }
    shader = shader_definition(r, definition);
    if (stream) {
        shader = shader_geometry_stream(r, shader, stream);
    }
    if (!shader) {
        f->error = -EINVAL;
    }
    return shader;
}

static int state(void *opaque, uint32_t context, ThufurStateStream *f)
{
    MetalContext *r = (__bridge MetalContext *)opaque;
    context_join(r);
    if (!r || !f || context >= THUFUR_EXT_MAX_CONTEXTS || r.job ||
        r->preparing) {
        return -EINVAL;
    }
    @autoreleasepool {
        NSMutableArray<MetalPreparation *> *leases = [NSMutableArray array];
        NSMutableArray<MetalShader *> *shaders = [NSMutableArray array];
        if (!f->loading) {
            for (MetalPreparation *lease in r->preparations.allValues) {
                if (lease.lease.context != context) {
                    continue;
                }
                [leases addObject:lease];
                for (MetalPipeline *p in lease.pipelines.allValues) {
                    if (![shaders containsObject:p.vertexShader]) {
                        [shaders addObject:p.vertexShader];
                    }
                    if (![shaders containsObject:p.pixelShader]) {
                        [shaders addObject:p.pixelShader];
                    }
                }
                for (MetalPreparedCompute *p in lease.computes.allValues) {
                    if (![shaders containsObject:p.shader]) {
                        [shaders addObject:p.shader];
                    }
                }
            }
            thufur_state_put(f, shaders.count, 4);
        }
        uint32_t shaderCount = f->loading ? (uint32_t)thufur_state_get(f, 4)
                                          : (uint32_t)shaders.count;
        if (shaderCount > THUFUR_EXT_PIPELINE_SLOTS * 8) {
            return -EINVAL;
        }
        for (uint32_t i = 0; i < shaderCount && !f->error; i++) {
            MetalShader *shader =
                shader_state(r, f->loading ? nil : shaders[i], f);
            if (f->loading && shader) {
                [shaders addObject:shader];
            }
        }
        if (shaders.count != shaderCount || f->error) {
            return f->error ?: -EINVAL;
        }
        if (!f->loading) {
            thufur_state_put(f, leases.count, 4);
        }
        uint32_t count = f->loading ? (uint32_t)thufur_state_get(f, 4)
                                    : (uint32_t)leases.count;
        if (count > THUFUR_EXT_PIPELINE_SLOTS) {
            return -EINVAL;
        }
        NSMutableIndexSet *seen = [NSMutableIndexSet indexSet];
        for (uint32_t i = 0; i < count && !f->error; i++) {
            MetalPreparation *lease = f->loading ? nil : leases[i];
            ThufurPipelineLease value =
                f->loading ? (ThufurPipelineLease){context, 0, 0} : lease.lease;
            thufur_state_u32(f, &value.slot, 1);
            thufur_state_u32(f, &value.kind, 1);
            if ([seen containsIndex:value.slot] || begin(opaque, &value)) {
                return -EINVAL;
            }
            [seen addIndex:value.slot];
            NSArray<MetalPipeline *> *programs = lease.pipelines.allValues;
            uint32_t programsCount = (uint32_t)programs.count;
            thufur_state_u32(f, &programsCount, 1);
            if (programsCount > 32) {
                f->error = -EINVAL;
            }
            for (uint32_t j = 0; j < programsCount && !f->error; j++) {
                MetalPipeline *p = f->loading ? nil : programs[j];
                uint32_t vertex =
                    f->loading
                        ? 0
                        : (uint32_t)[shaders indexOfObject:p.vertexShader];
                uint32_t pixel = f->loading ? 0
                                            : (uint32_t)[shaders
                                                  indexOfObject:p.pixelShader];
                thufur_state_u32(f, &vertex, 1);
                thufur_state_u32(f, &pixel, 1);
                MetalPipelineRecipe recipe = {0};
                if (!f->loading) {
                    memcpy(&recipe, p.recipe.bytes, sizeof(recipe));
                }
                thufur_state_u32(f, &recipe, sizeof(recipe) / 4);
                if (f->loading &&
                    (vertex >= shaders.count || pixel >= shaders.count ||
                     !recipe_valid(r, &recipe) ||
                     !pipeline_state(pipeline_recipe(
                         r, shaders[vertex], shaders[pixel], &recipe)))) {
                    f->error = -EINVAL;
                }
            }
            NSArray<MetalPreparedCompute *> *computes =
                lease.computes.allValues;
            uint32_t computeCount = (uint32_t)computes.count;
            /* Only the stream bounds a count: each entry reads its own
             * bytes, and the loop ends where the stream does. */
            thufur_state_u32(f, &computeCount, 1);
            for (uint32_t j = 0; j < computeCount && !f->error; j++) {
                MetalPreparedCompute *p = f->loading ? nil : computes[j];
                uint32_t shader =
                    f->loading ? 0 : (uint32_t)[shaders indexOfObject:p.shader];
                NSData *name = [p.name dataUsingEncoding:NSUTF8StringEncoding];
                uint32_t bytes = (uint32_t)name.length;
                thufur_state_u32(f, &shader, 1);
                thufur_state_u32(f, &bytes, 1);
                if (bytes == 0 || bytes > 256 || shader >= shaders.count) {
                    f->error = -EINVAL;
                    break;
                }
                if (f->loading) {
                    NSMutableData *loaded =
                        [NSMutableData dataWithLength:bytes];
                    thufur_state_read(f, loaded.mutableBytes, bytes);
                    NSString *function =
                        [[NSString alloc] initWithData:loaded
                                              encoding:NSUTF8StringEncoding];
                    if (!function ||
                        !compute_pipeline(r, shaders[shader], function)) {
                        f->error = -EINVAL;
                    }
                } else {
                    thufur_state_write(f, name.bytes, bytes);
                }
            }
            int result = end(opaque, f->loading && !f->error);
            if (result) {
                return -EINVAL;
            }
        }
        return f->error;
    }
}

/* A guest register read asks this, so it never joins the draw queue: a
 * queued draw waiting for a compile held the reading vCPU. Only the
 * adapter's thread, under the same lock, changes the builds. */
static int built(void *opaque)
{
    MetalContext *r = (__bridge MetalContext *)opaque;
    if (!r) {
        return -1;
    }
    NSMutableArray<MetalPipeline *> *building = [NSMutableArray array];
    int waited = 0;
    for (MetalPipeline *pipeline in r->building) {
        if (dispatch_group_wait(pipeline->built, DISPATCH_TIME_NOW)) {
            [building addObject:pipeline];
            /* A draw leaves out what a render pipeline building would
             * draw, so compute builds hold a batch, and render builds only
             * while a draw would still wait for them: a batch waits off the
             * adapter's lock. */
            waited += !r->asyncPipelines || pipeline->compute ||
                      dispatch_time(DISPATCH_TIME_NOW, 0) < pipeline->patience;
        }
    }
    r->building = building;
    return waited;
}

EXPORT const ThufurSVGA3DPipelines *thufur_svga3d_pipelines(void)
{
    static const ThufurSVGA3DPipelines api = {sizeof(api),     begin, end,
                                              release,         state, compute,
                                              select_pipeline, built};
    return &api;
}
