#include "internal.h"

id<MTLDepthStencilState> depth_state(MetalContext *r,
                                     const ThufurDepthStencilState *s)
{
    static const MTLCompareFunction compare[] = {0,
                                                 MTLCompareFunctionNever,
                                                 MTLCompareFunctionLess,
                                                 MTLCompareFunctionEqual,
                                                 MTLCompareFunctionLessEqual,
                                                 MTLCompareFunctionGreater,
                                                 MTLCompareFunctionNotEqual,
                                                 MTLCompareFunctionGreaterEqual,
                                                 MTLCompareFunctionAlways};
    unsigned func = s->depth_enable ? s->depth_func : 8;
    unsigned write = s->depth_enable && s->depth_write;
    BOOL enabled = s->stencil_enable || s->two_sided;
    unsigned back[] = {s->two_sided ? s->back_func : s->stencil_func,
                       s->two_sided ? s->back_fail : s->fail,
                       s->two_sided ? s->back_depth_fail : s->depth_fail,
                       s->two_sided ? s->back_pass : s->pass};
    if (!enabled && r->depthStates[write][func - 1]) {
        return r->depthStates[write][func - 1];
    }
    NSData *key = nil;
    if (enabled) {
        /* The reference is dynamic; normalize disabled depth before caching. */
        uint32_t values[] = {func,
                             write,
                             s->stencil_func,
                             s->read_mask,
                             s->write_mask,
                             s->fail,
                             s->depth_fail,
                             s->pass,
                             back[0],
                             back[1],
                             back[2],
                             back[3],
                             s->two_sided ? s->back_read_mask : s->read_mask,
                             s->two_sided ? s->back_write_mask : s->write_mask};
        key = [NSData dataWithBytes:values length:sizeof(values)];
        if (r->stencilStates[key]) {
            return r->stencilStates[key];
        }
    }
    MTLDepthStencilDescriptor *d = [MTLDepthStencilDescriptor new];
    d.depthCompareFunction = compare[func];
    d.depthWriteEnabled = write;
    if (enabled) {
        static const MTLStencilOperation operations[] = {
            0,
            MTLStencilOperationKeep,
            MTLStencilOperationZero,
            MTLStencilOperationReplace,
            MTLStencilOperationIncrementClamp,
            MTLStencilOperationDecrementClamp,
            MTLStencilOperationInvert,
            MTLStencilOperationIncrementWrap,
            MTLStencilOperationDecrementWrap};
        for (unsigned face = 0; face <= s->two_sided; face++) {
            MTLStencilDescriptor *stencil = [MTLStencilDescriptor new];
            stencil.stencilCompareFunction =
                compare[face ? back[0] : s->stencil_func];
            stencil.readMask = face ? s->back_read_mask : s->read_mask;
            stencil.writeMask = face ? s->back_write_mask : s->write_mask;
            stencil.stencilFailureOperation =
                operations[face ? back[1] : s->fail];
            stencil.depthFailureOperation =
                operations[face ? back[2] : s->depth_fail];
            stencil.depthStencilPassOperation =
                operations[face ? back[3] : s->pass];
            d.backFaceStencil = stencil;
            if (!face) {
                d.frontFaceStencil = stencil;
            }
        }
    }
    id<MTLDepthStencilState> native =
        [r->device newDepthStencilStateWithDescriptor:d];
    if (native) {
        if (key) {
            if (r->stencilStates.count >= 64) {
                [r->stencilStates removeAllObjects];
            }
            r->stencilStates[key] = native;
        } else {
            r->depthStates[write][func - 1] = native;
        }
    }
    return native;
}
