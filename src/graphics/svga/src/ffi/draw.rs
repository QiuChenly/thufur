use crate::draw::{
    self, Input, Plan, Request,
    fragment::{self, Fragment, Params},
};
use std::slice;

/// # Safety
/// `state` points to one readable, aligned sampler descriptor.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn thufur_sampler_valid(state: *const draw::Sampler) -> bool {
    // SAFETY: The caller supplies a readable descriptor; null is rejected.
    unsafe { state.as_ref() }.is_some_and(draw::Sampler::valid)
}

#[unsafe(no_mangle)]
pub extern "C" fn thufur_sampler_effective(state: draw::Sampler) -> draw::Sampler {
    state.effective()
}

#[unsafe(no_mangle)]
pub extern "C" fn thufur_texture_view_overlaps(
    view: draw::TextureView,
    face: u32,
    level: u32,
    layers: u32,
    volume: bool,
) -> bool {
    view.overlaps(face, level, layers, volume)
}

/// # Safety
/// input and its non-null arrays are aligned initialized storage, live for the
/// call; output is one disjoint, writable parameter record.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn thufur_fragment_params(
    input: *const fragment::Input,
    output: *mut Params,
) -> bool {
    // SAFETY: The caller lends one input record, its arrays and one output
    // record under the ABI contract; a null required one is refused.
    let (fragment, output) = unsafe {
        let (Some(input), Some(output)) = (input.as_ref(), output.as_mut()) else {
            return false;
        };
        let (Some(samplers), Some(blend), Some(alpha_test), Some(fog), Some(fog_formula)) = (
            input.samplers.as_ref(),
            input.blend.as_ref(),
            input.alpha_test.as_ref(),
            input.fog.as_ref(),
            input.fog_formula.as_ref(),
        ) else {
            return false;
        };
        let fragment = Fragment {
            input,
            samplers,
            blend,
            alpha_test,
            fog,
            fog_formula,
            blend_color: input.blend_color.as_ref(),
            scissor: input.scissor.as_ref(),
            colors: input.colors.as_ref(),
        };
        (fragment, output)
    };
    output.pack(&fragment);
    true
}

/// # Safety
/// state points to one initialized, exclusively writable depth/stencil record.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn thufur_depth15_state(state: *mut [u32; 18]) {
    // SAFETY: The caller provides one aligned live state record.
    if let Some(state) = unsafe { state.as_mut() } {
        draw::depth15_state(state);
    }
}

/// # Safety
/// request and its non-null arrays are aligned initialized storage, live for
/// the call. output is disjoint writable Plan storage; rejection preserves it.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn thufur_draw_plan(request: *const Request, output: *mut Plan) -> bool {
    if request.is_null() || output.is_null() {
        return false;
    }
    // SAFETY: The caller borrows one complete aligned request.
    let r = unsafe { &*request };
    if !r.shape_valid() {
        return false;
    }
    let count = r.count as usize;
    // SAFETY: Shape checks bound the variable arrays; the fixed records and
    // arrays are initialized and live under the caller's ABI contract, and a
    // null one refuses the request.
    let input = unsafe {
        let (Some(blend), Some(alpha), Some(depth), Some(samplers)) = (
            r.blend.as_ref(),
            r.alpha.as_ref(),
            r.depth.as_ref(),
            r.samplers.as_ref(),
        ) else {
            return false;
        };
        let (Some(depth_range), Some(fog), Some(fog_formula), Some(clip_planes)) = (
            r.depth_range.as_ref(),
            r.fog.as_ref(),
            r.fog_formula.as_ref(),
            r.clip_planes.as_ref(),
        ) else {
            return false;
        };
        if r.slots.is_null() {
            return false;
        }
        Input {
            request: r,
            slots: slice::from_raw_parts(r.slots, r.attribute_count as usize),
            blend,
            alpha,
            depth,
            samplers,
            points: r.points.as_ref(),
            markers: if r.markers.is_null() {
                None
            } else {
                Some(slice::from_raw_parts(r.markers, count / 3))
            },
            coordinates: if r.coordinates.is_null() {
                None
            } else {
                Some(slice::from_raw_parts(r.coordinates, count / 3))
            },
            depth_range,
            fog,
            fog_formula,
            clip_planes,
        }
    };
    let Some(plan) = draw::plan(input) else {
        return false;
    };
    // SAFETY: output is aligned writable storage disjoint from all inputs.
    unsafe { output.write(plan) };
    true
}
