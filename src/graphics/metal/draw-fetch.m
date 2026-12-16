#include "draw-internal.h"

BOOL draw_uses_pulling(const MetalDraw *s)
{
    if (s->expansion->fetch->indirect ||
        (s->r->preparing &&
         s->r->preparing.lease.kind != THUFUR_EXT_PIPELINE_DRAW)) {
        return NO;
    }
    return !s->r->statisticsSelected && !s->expansion->auto_buffer &&
           s->ps->spillRegisters[0] == UINT32_MAX &&
           (s->expansion->topology >= 1 && s->expansion->topology <= 6 &&
            s->expansion->topology != 2) &&
           !s->expansion->capture && !s->gs && !s->capture &&
           !s->polygonSlope && !draw_conditional_passes(s) &&
           !s->vs->cullDistances && !s->raster->fill_mode[0] &&
           !s->raster->fill_mode[1] &&
           !(s->raster->lines && draw_rasterizes_lines(s) &&
             thufur_line_state_expanded(*s->raster->lines));
}

int draw_prepare_fetch(MetalDraw *s)
{
    const ThufurGeometryDraw *draw = s->expansion;
    const ThufurVertexFetch *fetch = draw->fetch;
    if (s->vs->interface.major < 4 || !fetch->count || !fetch->instances) {
        return -1;
    }
    uint32_t inputs = s->draw->attribute_count;
    s->fetch->layout.count = s->vs->attributeCount;
    s->fetch->layout.base_instance = fetch->base_instance;
    for (unsigned i = 0; i < s->vs->attributeCount; i++) {
        unsigned j = 0;
        while (j < inputs && s->draw->slots[j] != s->vs->slots[i]) {
            j++;
        }
        if (j == inputs) {
            /* The zeroed element retains packed-input defaults. */
            continue;
        }
        s->fetch->layout.elements[i].format =
            thufur_vertex_pull_format(draw->vertex_formats[j]);
        if (!s->fetch->layout.elements[i].format.unit) {
            metal_report(THUFUR_REPORT_ERROR, NULL,
                         "Unsupported vertex format %u",
                         draw->vertex_formats[j]);
            return -1;
        }
        s->fetch->layout.elements[i].offset = draw->vertex_offsets[j];
        s->fetch->layout.elements[i].minimum = fetch->offsets[j];
        s->fetch->layout.elements[i].stride = draw->vertex_strides[j];
        s->fetch->layout.elements[i].bytes = draw->vertex_lengths[j];
        s->fetch->layout.elements[i].instance = draw->vertex_rates[j];
        /* Native addresses include the draw base; D3D system IDs do not. */
        if (s->fetch->layout.elements[i].format.kind == 9 &&
            !draw->vertex_rates[j]) {
            s->fetch->layout.elements[i].offset =
                fetch->index_width ? (uint32_t)fetch->base_vertex
                                   : fetch->first - s->fetch->slice.first;
        }
        MetalStreamBuffer *buffer =
            (__bridge MetalStreamBuffer *)draw->vertex_buffers[j];
        if (buffer.storage.length != s->fetch->layout.elements[i].bytes) {
            fprintf(
                stderr,
                "thufur_metal vertex_buffer_error slot=%u bytes=%u storage=%lu\n",
                s->vs->slots[i], s->fetch->layout.elements[i].bytes,
                (unsigned long)buffer.storage.length);
            return -1;
        }
        s->fetch->buffers[i] = buffer.storage;
        s->fetch->layout.elements[i].address = buffer.storage.gpuAddress;
    }
    if (fetch->indirect) {
        if (fetch_storage(s->r, s->fetch)) {
            return -3;
        }
        s->fetch->indirect = (__bridge MetalIndirectDraw *)fetch->indirect;
        s->pulled = NO;
        s->geometry.preflight = NO;
        s->geometry.stagingBytes = s->fetch->params.length;
        return 0;
    }
    /* Indices without a buffer are the zeros after the slice's counts. */
    BOOL unbound = fetch->index_width && !fetch->index_buffer;
    if (fetch->index_width) {
        MetalStreamBuffer *buffer =
            (__bridge MetalStreamBuffer *)fetch->index_buffer;
        if (fetch->index_width != 2 && fetch->index_width != 4) {
            return -1;
        }
        s->fetch->index = buffer.storage;
    }
    s->pulled = draw_uses_pulling(s);
    BOOL strip = draw->topology == 4 || draw->topology == 5 ||
                 draw->topology == 6 || draw->topology == 8 ||
                 draw->topology == 10;
    BOOL assembled = !(s->pulled && s->fetch->direct) && draw->topology < 11 &&
                     (strip || fetch->index_width);
    if ((!s->pulled || assembled || unbound) && fetch_storage(s->r, s->fetch)) {
        return -3;
    }
    if (unbound) {
        s->fetch->index = s->fetch->params;
    }
    if (s->pulled && s->fetch->direct) {
        if (fetch->index_width) {
            s->fetch->indices = s->fetch->index;
            s->fetch->indexOffset = fetch->index_offset;
        }
    } else if (assembled) {
        uint32_t width = draw->topology == 2                            ? 1
                         : (draw->topology == 3 || draw->topology == 4) ? 2
                         : (draw->topology == 1 || draw->topology == 5 ||
                            draw->topology == 6)
                             ? 3
                         : (draw->topology == 7 || draw->topology == 8) ? 4
                                                                        : 6;
        s->fetch->indices = s->fetch->params;
        s->fetch->arguments = s->fetch->params;
        if (s->r->profile) {
            fprintf(stderr,
                    "thufur_metal assemble topology=%u index_width=%u count=%u "
                    "pulled=%u restart=%u direct=%u capture=%u slope=%u\n",
                    draw->topology, fetch->index_width, fetch->count, s->pulled,
                    fetch->native_restart, s->fetch->direct, s->capture,
                    s->polygonSlope);
        }
        id<MTLComputePipelineState> pipeline =
            stream_pipeline(s->r, @"thufur_assemble");
        if (!pipeline) {
            return -3;
        }
        MetalFetchSpan span = {
            fetch->first,
            fetch->count,
            fetch->base_instance + fetch->instance_offset,
            fetch->index_buffer ? fetch->index_offset : 0,
            fetch->index_width,
            (uint32_t)fetch->base_vertex,
            (draw->topology == 2 || draw->topology >= 7) ? 6 : 3,
            width,
            0,
            draw->auto_offset,
            draw->auto_stride,
            fetch->instances,
            (uint32_t)((__bridge MetalStreamBuffer *)fetch->index_buffer)
                .storage.length,
            fetch->index_base};
        struct {
            uint32_t values[4];
        } control = {{draw->topology, s->fetch->slice.first == 0,
                      s->fetch->last, fetch->index_buffer && fetch->cut}};
        MetalFetch state = *s->fetch;
        MetalStreamBuffer *counter =
            (__bridge MetalStreamBuffer *)draw->auto_buffer;
        id<MTLBuffer> filled = counter.filled ?: state.params;
        s->fetch->assemble = ^(id<MTLComputeCommandEncoder> compute) {
          [compute setComputePipelineState:pipeline];
          [compute setBytes:&span length:sizeof(span) atIndex:0];
          [compute setBytes:&control length:sizeof(control) atIndex:1];
          [compute setBuffer:state.index ?: state.params offset:0 atIndex:2];
          [compute setBuffer:state.state offset:state.stateOffset atIndex:3];
          [compute setBuffer:state.indices offset:state.indexOffset atIndex:4];
          [compute setBuffer:state.params offset:0 atIndex:5];
          [compute setBuffer:state.arguments offset:16 atIndex:6];
          [compute setBuffer:filled offset:0 atIndex:7];
          NSUInteger threads = 256;
          while (threads > pipeline.maxTotalThreadsPerThreadgroup ||
                 threads > span.count) {
              threads /= 2;
          }
          [compute dispatchThreadgroups:MTLSizeMake(1, 1, 1)
                  threadsPerThreadgroup:MTLSizeMake(threads, 1, 1)];
        };
        /* Expansion runs assembly with its own stages, since a slice it
         * splits must leave assembly history unchanged. */
        if (s->pulled && !s->r->batch) {
            id<MTLCommandBuffer> command =
                geometry_command(s->r, &s->geometry, NO);
            id<MTLComputeCommandEncoder> compute =
                [command computeCommandEncoder];
            profile_name(compute, "draw-fetch");
            if (!compute) {
                return -4;
            }
            s->fetch->assemble(compute);
            [compute endEncoding];
            geometry_encoded(s->r, &s->geometry);
        }
        s->fetch->index = s->fetch->indices;
    }
    s->geometry.preflight = s->pulled;
    s->geometry.stagingBytes =
        s->fetch->params.length +
        (s->fetch->state != s->fetch->params ? s->fetch->state.length : 0);
    if (s->pulled) {
        s->r->draws++;
        s->r->accepted++;
    }
    return 0;
}

/* A slice that is the whole draw keeps assembly's history beside its counts;
 * slices of one draw share a buffer of their own. */
int fetch_storage(MetalContext *r, MetalFetch *fetch)
{
    if (fetch->params) {
        return 0;
    }
    fetch->params = staging_buffer(r, fetch->bytes);
    if (!fetch->params) {
        return -3;
    }
    memcpy(fetch->params.contents, fetch->counts, sizeof(fetch->counts));
    if (!fetch->state) {
        fetch->state = fetch->params;
        fetch->stateOffset = 48;
    }
    return 0;
}

int fetch_draw(MetalContext *r, const ThufurGeometryDraw *draw,
               MetalFetchDraw encode)
{
    if (!r || !draw->fetch) {
        return -1;
    }
    @synchronized(context_lock(r)) {
        ThufurVertexSliceInput input = {.topology = draw->topology,
                                        .count = draw->fetch->count,
                                        .instances = draw->fetch->instances,
                                        .maximum = 131070,
                                        .indexed =
                                            draw->fetch->index_width != 0};
        id<MTLBuffer> history = nil;
        const ThufurRasterState *original = &draw->draw.raster;
        if (draw->draw.vertex_shader >= SHADER_SLOTS ||
            draw->draw.pixel_shader >= SHADER_SLOTS) {
            return -1;
        }
        MetalShader *vs = r->shaders[0][draw->draw.vertex_shader];
        MetalShader *ps = r->shaders[1][draw->draw.pixel_shader];
        MetalShader *gs =
            draw->shader < SHADER_SLOTS ? r->shaders[2][draw->shader] : nil;
        if (gs && draw->rasterize) {
            gs = shader_geometry_stream(r, gs, draw->raster_stream);
        }
        if (!vs || !ps || (draw->shader != UINT32_MAX && !gs)) {
            return -1;
        }
        ThufurPatchTopology patch = thufur_patch_topology(draw->topology);
        BOOL retained =
            r->statisticsSelected || draw->auto_buffer || draw->capture || gs ||
            draw->fetch->indirect || draw->topology == 2 ||
            draw->topology >= 7 ||
            conditional_passes(r, ps, &draw->draw.depth_stencil) ||
            vs->cullDistances || original->fill_mode[0] ||
            original->fill_mode[1] ||
            (original->lines && rasterizes_lines(nil, nil, draw->topology) &&
             thufur_line_state_expanded(*original->lines));
        if (retained) {
            /* Start from the largest slice and halve until its expansion
             * fits the transient bound. */
            input.maximum = 1 << 16;
            uint32_t width = draw->topology == 2                            ? 1
                             : (draw->topology == 3 || draw->topology == 4) ? 2
                             : (draw->topology == 7 || draw->topology == 8)
                                 ? (gs ? 4 : 2)
                             : (draw->topology >= 9 && gs) ? 6
                                                           : 3;
            uint32_t step = draw->topology == 2 || draw->topology >= 7 ? 6 : 3;
            if (patch.points) {
                /* Size slices from per-patch scratch, leaving half the
                 * transient bound for the stages that follow. */
                MetalShader *hull = ((__bridge MetalTessellationBindings *)
                                         draw->tessellation[0])
                                        .shader;
                MetalShader *domain = ((__bridge MetalTessellationBindings *)
                                           draw->tessellation[1])
                                          .shader;
                if (!hull || !domain) {
                    return -1;
                }
                uint64_t points = hull->tessellation.patch_points;
                uint32_t output = hull->tessellation.output == 1   ? 1
                                  : hull->tessellation.output == 2 ? 2
                                                                   : 3;
                uint64_t perPatch =
                    points *
                        (domain->outputStride * 16 + domain->outputBytes + 8) +
                    (uint64_t)hull->tessellation.patch_indices * 8 +
                    (patch.points + hull->tessellation.output_points + 1) *
                        512 +
                    patch.points *
                        (vs->outputStride * 16 + vs->outputBytes + 16);
                if (gs) {
                    perPatch += (uint64_t)hull->tessellation.patch_indices /
                                output * gs->geometry[3] * gs->geometry[2] *
                                (gs->outputStride * 32 + 8);
                }
                /* A patch whose worst case cannot fit reads back real counts,
                 * so several still share a slice. */
                uint64_t budget = thufur_transient_bytes() / 2;
                input.maximum = perPatch > budget
                                    ? (gs ? 8 : 1)
                                    : (uint32_t)MIN(4096, budget / perPatch);
            }
            for (; !patch.points;) {
                ThufurExpansionResult candidate =
                    thufur_geometry_expansion((ThufurExpansionInput){
                        .vertices = input.maximum * step,
                        .step = step,
                        .input = width == 4   ? 6
                                 : width == 6 ? 7
                                              : width,
                        .output = gs           ? gs->geometry[1]
                                  : width == 1 ? 1
                                  : width == 2 ? 3
                                               : 5,
                        .maximum = gs ? gs->geometry[2] : width,
                        .instances = gs ? gs->geometry[3] : 1,
                        .attribute_bytes = vs->attributeCount * 16,
                        .vertex_bytes = vs->outputBytes,
                        .output_bytes = gs ? gs->outputBytes : vs->outputBytes,
                        .source = THUFUR_EXPANSION_FETCH,
                        .source_stride = vs->outputStride * 16,
                        .output_stride = (gs ?: vs)->outputStride * 16});
                uint32_t stride = gs ? gs->outputBytes : vs->outputBytes;
                if (!candidate.reason &&
                    (!stride ||
                     !thufur_geometry_legacy(candidate.plan, stride).reason)) {
                    break;
                }
                if (input.maximum <= 2) {
                    return -5;
                }
                input.maximum /= 2;
            }
        }
        /* D3D cuts lists and strips by restarting the primitive (11.3 spec
         * 8.12), as Metal's primitive restart does, and both take a strip
         * triangle's first vertex as provoking. Assembly keeps history across
         * slices, so one draw uses a single path, and a strip draws directly
         * only when each slice holds the whole strip. */
        const ThufurVertexFetch *whole = draw->fetch;
        ThufurVertexSlice initial = thufur_vertex_slice(input, 0, 0);
        BOOL strip = draw->topology == 4 || draw->topology == 5;
        BOOL direct =
            (draw->topology == 1 || draw->topology == 3 ||
             (strip && initial.count == input.count)) &&
            whole->native_restart &&
            (whole->index_width
                 ? whole->index_buffer &&
                       !(whole->index_offset % whole->index_width) &&
                       (uint64_t)whole->index_offset +
                               (uint64_t)whole->count * whole->index_width <=
                           ((__bridge MetalStreamBuffer *)whole->index_buffer)
                               .storage.length
                 : strip);
        if ((retained || initial.count < input.count ||
             initial.instances < input.instances) &&
            defer_draw(r)) {
            return -4;
        }
        uint32_t first = 0, instance = 0;
        if (patch.points && r->profile) {
            fprintf(
                stderr,
                "thufur_metal tessellation count=%u instances=%u maximum=%u\n",
                input.count, input.instances, input.maximum);
        }
        while (instance < input.instances) {
            ThufurVertexSliceInput bounded = input;
            MetalIndirectDraw *indirect =
                (__bridge MetalIndirectDraw *)draw->fetch->indirect;
            if (indirect) {
                uint32_t unit = patch.points
                                    ?: input.topology == 1 ? 3
                                   : input.topology == 3   ? 2
                                   : input.topology == 7   ? 4
                                   : input.topology == 9   ? 6
                                                           : 1;
                uint64_t end =
                    (uint64_t)first + ((uint64_t)indirect.primitives -
                                       (first / unit) % indirect.primitives) *
                                          unit;
                bounded.count = (uint32_t)MIN(end, input.count);
            }
            ThufurVertexSlice slice =
                thufur_vertex_slice(bounded, first, instance);
            if (!slice.count) {
                return -1;
            }
            ThufurVertexFetch fetch = *draw->fetch;
            fetch.count = slice.count;
            fetch.instances = slice.instances;
            fetch.first += slice.first;
            fetch.index_offset += (uint64_t)slice.first * fetch.index_width;
            fetch.instance_offset = slice.instance;
            fetch.primitive_offset = slice.first / (patch.points ? patch.points
                                                    : input.topology == 1 ? 3
                                                    : input.topology == 3 ? 2
                                                    : input.topology == 7 ? 4
                                                    : input.topology == 9 ? 6
                                                                          : 1);
            if (indirect) {
                fetch.primitive_offset %= indirect.primitives;
            }
            /* A slice that is the whole draw as recorded is that record. */
            const ThufurRasterState *whole = &draw->draw.raster;
            const ThufurGeometryDraw *sliced = draw;
            ThufurGeometryDraw part;
            if (fetch.count != draw->fetch->count ||
                fetch.instances != draw->fetch->instances || slice.first ||
                fetch.instance_offset != draw->fetch->instance_offset ||
                fetch.primitive_offset != draw->fetch->primitive_offset ||
                whole->primitive_types || whole->points ||
                whole->point_coordinates ||
                whole->primitive_period != slice.primitives ||
                draw->draw.vertex_count != slice.vertices) {
                geometry_copy(&part, draw);
                part.fetch = &fetch;
                part.draw.raster.primitive_types = NULL;
                part.draw.raster.points = NULL;
                part.draw.raster.point_coordinates = NULL;
                part.draw.raster.primitive_period = slice.primitives;
                part.draw.vertex_count = slice.vertices;
                sliced = &part;
            }
            MetalFetch state = {
                .slice = slice,
                .counts = {slice.vertices, slice.primitives * slice.instances,
                           slice.primitives, fetch.primitive_offset},
                .last = (uint64_t)first + slice.count >= input.count,
                .direct = direct};
            uint32_t width = patch.points          ? patch.points
                             : input.topology == 2 ? 1
                             : (input.topology == 3 || input.topology == 4) ? 2
                             : (input.topology == 1 || input.topology == 5 ||
                                input.topology == 6)
                                 ? 3
                             : (input.topology == 7 || input.topology == 8) ? 4
                                                                            : 6;
            BOOL assembled = indirect || (input.indexed && !patch.points) ||
                             input.topology == 4 || input.topology == 5 ||
                             input.topology == 6 || input.topology == 8 ||
                             input.topology == 10;
            state.indexOffset = 128;
            state.bytes = 128 + (assembled ? slice.primitives * width * 4 : 0);
            if (slice.count < input.count ||
                slice.instances < input.instances) {
                if (!history) {
                    history =
                        working_buffer(r, 80, MTLResourceStorageModePrivate);
                    if (!history) {
                        return -3;
                    }
                }
                state.state = history;
            }
            int status = encode(sliced, &state);
            if (status == METAL_GEOMETRY_SPLIT) {
                if (input.maximum <= 1) {
                    return -5;
                }
                input.maximum /= 2;
                if (r->profile) {
                    fprintf(stderr,
                            "thufur_metal geometry_split maximum=%u "
                            "topology=%u count=%u instances=%u gs=%u "
                            "retained=%u\n",
                            input.maximum, input.topology, input.count,
                            input.instances, gs != nil, retained);
                }
                continue;
            }
            if (history) {
                end_render(r);
            }
            if (status) {
                return status;
            }
            first += slice.count;
            width = patch.points          ? patch.points
                    : input.topology == 1 ? 3
                    : input.topology == 3 ? 2
                    : input.topology == 7 ? 4
                    : input.topology == 9 ? 6
                                          : 1;
            if (first >=
                input.count - (input.indexed ? 0 : input.count % width)) {
                first = 0;
                instance += slice.instances;
            }
        }
        trim_scratch(r);
        return 0;
    }
}

int fetch_pull(MetalContext *r, const ThufurGeometryDraw *draw,
               MetalFetch *fetch, id<MTLComputeCommandEncoder> compute,
               id<MTLBuffer> attributes, NSUInteger attributeOffset,
               id<MTLBuffer> arguments, NSUInteger argumentOffset,
               uint32_t step, uint32_t width)
{
    const ThufurVertexFetch *source = draw->fetch;
    MetalFetchSpan span = {
        source->first,
        source->count,
        source->instance_offset,
        source->index_buffer ? source->index_offset : 0,
        source->index_width,
        (uint32_t)source->base_vertex,
        step,
        width,
        fetch->indices != nil,
        draw->auto_offset,
        draw->auto_stride,
        source->instances,
        (uint32_t)((__bridge MetalStreamBuffer *)source->index_buffer)
            .storage.length,
        source->index_base};
    fetch->layout.topology = draw->topology;
    id<MTLComputePipelineState> pipeline = stream_pipeline(r, @"thufur_fetch");
    if (!pipeline) {
        return -4;
    }
    if (source->indirect) {
        MetalIndirectDraw *indirect =
            (__bridge MetalIndirectDraw *)source->indirect;
        id<MTLComputePipelineState> gather =
            indirect_pipeline(r, @"thufur_draw_fetch");
        if (!gather) {
            return -4;
        }
        id<MTLComputePipelineState> map =
            indirect_pipeline(r, @"thufur_draw_indices");
        if (!map) {
            return -4;
        }
        [compute setComputePipelineState:map];
        [compute setBuffer:indirect.indices ?: indirect.state
                    offset:0
                   atIndex:0];
        [compute setBuffer:indirect.state offset:0 atIndex:1];
        [compute setBuffer:fetch->params offset:fetch->indexOffset atIndex:2];
        [compute setBytes:indirect.parameters.bytes
                   length:indirect.parameters.length
                  atIndex:3];
        [compute setBytes:&span length:sizeof(span) atIndex:4];
        [compute
             dispatchThreadgroups:MTLSizeMake(1, 1, 1)
            threadsPerThreadgroup:MTLSizeMake(
                                      MIN(256u,
                                          map.maxTotalThreadsPerThreadgroup),
                                      1, 1)];
        [compute memoryBarrierWithScope:MTLBarrierScopeBuffers];
        [compute setComputePipelineState:gather];
        [compute setBytes:&fetch->layout
                   length:sizeof(fetch->layout)
                  atIndex:0];
        [compute setBuffer:attributes offset:attributeOffset atIndex:2];
        [compute setBuffer:fetch->params offset:0 atIndex:3];
        [compute setBuffer:arguments offset:argumentOffset atIndex:4];
        [compute setBytes:&span length:sizeof(span) atIndex:5];
        [compute setBuffer:fetch->params offset:fetch->indexOffset atIndex:6];
        [compute setBuffer:indirect.state offset:0 atIndex:7];
        for (unsigned i = 0; i < fetch->layout.count; i++) {
            if (fetch->buffers[i]) {
                [compute useResource:fetch->buffers[i]
                               usage:MTLResourceUsageRead];
            }
        }
        [compute dispatchThreads:MTLSizeMake(fetch->slice.vertices, 1, 1)
            threadsPerThreadgroup:MTLSizeMake(MIN(fetch->slice.vertices,
                                                  gather.threadExecutionWidth),
                                              1, 1)];
        [compute memoryBarrierWithScope:MTLBarrierScopeBuffers];
        return 0;
    }
    if (draw->auto_buffer && !fetch->indices) {
        MetalStreamBuffer *counter =
            (__bridge MetalStreamBuffer *)draw->auto_buffer;
        id<MTLComputePipelineState> count =
            stream_pipeline(r, @"thufur_fetch_count");
        if (!count) {
            return -4;
        }
        [compute setComputePipelineState:count];
        [compute setBytes:&span length:sizeof(span) atIndex:0];
        [compute setBuffer:counter.filled offset:0 atIndex:1];
        [compute setBuffer:fetch->params offset:0 atIndex:2];
        uint32_t topology = draw->topology;
        [compute setBytes:&topology length:4 atIndex:3];
        [compute dispatchThreads:MTLSizeMake(1, 1, 1)
            threadsPerThreadgroup:MTLSizeMake(1, 1, 1)];
        [compute memoryBarrierWithScope:MTLBarrierScopeBuffers];
    }
    [compute setBytes:&fetch->layout length:sizeof(fetch->layout) atIndex:0];
    [compute setBuffer:attributes offset:attributeOffset atIndex:2];
    [compute setBuffer:fetch->params offset:0 atIndex:3];
    [compute setBuffer:arguments offset:argumentOffset atIndex:4];
    [compute setBytes:&span length:sizeof(span) atIndex:5];
    [compute setBuffer:fetch->index ?: arguments
                offset:fetch->indices ? fetch->indexOffset
                       : fetch->index ? 0
                                      : argumentOffset
               atIndex:6];
    for (unsigned i = 0; i < fetch->layout.count; i++) {
        if (fetch->buffers[i]) {
            [compute useResource:fetch->buffers[i] usage:MTLResourceUsageRead];
        }
    }
    [compute setComputePipelineState:pipeline];
    [compute dispatchThreads:MTLSizeMake(fetch->slice.vertices, 1, 1)
        threadsPerThreadgroup:MTLSizeMake(MIN(fetch->slice.vertices,
                                              pipeline.threadExecutionWidth),
                                          1, 1)];
    [compute memoryBarrierWithScope:MTLBarrierScopeBuffers];
    return 0;
}
