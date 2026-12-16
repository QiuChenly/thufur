#include "internal.h"

static uint32_t maximum(void *opaque)
{
    MetalContext *r = (__bridge MetalContext *)opaque;
    return r && [r->device supportsFamily:MTLGPUFamilyMac2]
               ? THUFUR_COLOR_TARGETS
               : 1;
}

int target_views(MetalContext *r, const ThufurColorTarget *colors,
                 MetalTargets *group)
{
    group->first = THUFUR_COLOR_TARGETS;
    if (maximum((__bridge void *)r) < THUFUR_COLOR_TARGETS ||
        !thufur_color_targets_valid(colors)) {
        return -1;
    }
    for (unsigned i = 0; i < THUFUR_COLOR_TARGETS; i++) {
        const ThufurColorTarget *c = &colors[i];
        if (c->surface == UINT32_MAX) {
            continue;
        }
        if (c->surface >= IMAGE_IDS) {
            return -1;
        }
        MetalSurface *view =
            c->buffer ? buffer_target(r, c)
                      : render_surface(surface_at(r, c->surface), c->face,
                                       c->level, c->view_format, c->layers);
        if (!view.texture) {
            return -1;
        }
        if (group->first == THUFUR_COLOR_TARGETS) {
            group->first = i;
            group->width = view.width;
            group->height = view.height;
            group->volume = MAX(1u, view.volume);
        } else if (MAX(1u, view.samples) !=
                   MAX(1u, group->views[group->first].samples)) {
            return -1;
        } else {
            group->mismatched |=
                view.width != group->width || view.height != group->height;
            group->width = MIN(group->width, view.width);
            group->height = MIN(group->height, view.height);
            group->volume = MIN(group->volume, MAX(1u, view.volume));
        }
        group->views[i] = view;
        group->masks[i] = thufur_color_write_mask(view.format, c->write_mask);
    }
    return 0;
}

static int targets_clear(void *opaque, const ThufurTargetClear *input)
{
    MetalContext *r = (__bridge MetalContext *)opaque;
    if (!r || !input) {
        return -1;
    }
    @autoreleasepool {
        @synchronized(context_lock(r)) {
            for (unsigned i = 0; i < THUFUR_COLOR_TARGETS; i++) {
                if (input->colors[i].view_format ||
                    input->colors[i].layers > 1) {
                    return -1;
                }
            }
            MetalTargets group = {0};
            if (target_views(r, input->colors, &group) ||
                (group.first == THUFUR_COLOR_TARGETS &&
                 (input->input.flags & 1))) {
                return -1;
            }
            ThufurDepthStencilClear plans[THUFUR_COLOR_TARGETS];
            unsigned count = 0;
            for (unsigned i = 0; i < THUFUR_COLOR_TARGETS; i++) {
                if (!(input->input.flags & 1) || !group.views[i]) {
                    continue;
                }
                const ThufurColorTarget *view = &input->colors[i];
                ThufurDepthStencilClear c = input->input;
                c.color = view->surface;
                c.color_face = view->face;
                c.color_level = view->level;
                c.color_srgb &= group.views[i].format != 32;
                if (count) {
                    c.flags &= 1;
                }
                if (c.flags) {
                    plans[count++] = c;
                }
            }
            if (!count) {
                plans[count++] = input->input;
                plans[0].color = UINT32_MAX;
                plans[0].color_srgb = 0;
            }
            for (unsigned i = 0; i < count; i++) {
                int result = depth_clear_check(opaque, &plans[i]);
                if (result) {
                    return result;
                }
            }
            for (unsigned i = 0; i < count; i++) {
                int result = depth_clear(opaque, &plans[i]);
                if (result) {
                    return result;
                }
            }
            return 0;
        }
    }
}

__attribute__((visibility("default"))) const ThufurSVGATargets *
thufur_svga3d_targets(void)
{
    static const ThufurSVGATargets api = {sizeof(api), maximum, targets_clear,
                                          buffer_clear};
    return &api;
}
