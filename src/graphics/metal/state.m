#include "internal.h"
#include "thufur/pixels.h"

static int state_transfer(void *opaque, uint32_t sid, uint32_t level,
                          void *pixels, size_t bytes, BOOL writing)
{
    @autoreleasepool {
        MetalContext *r = (__bridge MetalContext *)opaque;
        if (!r || sid >= IMAGE_IDS || !pixels ||
            level >= THUFUR_ALPHA_MIP_LEVELS) {
            return -1;
        }
        @synchronized(context_lock(r)) {
            MetalSurface *s = surface_at(r, sid);
            if (!s) {
                return -1;
            }
            if (s.samples > 1) {
                return level ? -1
                             : multisample_state(r, s, 0, 0, s.height, pixels,
                                                 bytes, writing);
            }
            if (s.texture) {
                return writing
                           ? mip_upload(opaque, sid, 0, level, pixels, bytes)
                           : mip_read(opaque, sid, 0, level, pixels, bytes);
            }
            if (s.format != 8 && s.format != 10) {
                return depth_storage_io(r, s, 0, level, pixels, bytes, writing);
            }
            uint32_t width = MAX(1u, s.width >> level),
                     height = MAX(1u, s.height >> level);
            if (bytes != (uint64_t)width * height * 4) {
                return -1;
            }
            NSMutableData *raw = working_data(r, bytes / 2);
            if (!raw) {
                return -3;
            }
            if (writing && !thufur_depth_pack(pixels, raw.mutableBytes,
                                              width * 2, width, height, 16)) {
                return -1;
            }
            int result = depth_storage_io(r, s, 0, level, raw.mutableBytes,
                                          raw.length, writing);
            if (!result && !writing &&
                !thufur_depth_unpack(raw.bytes, width * 2, width, height, 16,
                                     pixels)) {
                return -4;
            }
            return result;
        }
    }
}

int state_read(void *r, uint32_t sid, uint32_t level, void *pixels,
               size_t bytes)
{
    return state_transfer(r, sid, level, pixels, bytes, NO);
}
int state_write(void *r, uint32_t sid, uint32_t level, const void *pixels,
                size_t bytes)
{
    return state_transfer(r, sid, level, (void *)pixels, bytes, YES);
}
