#ifndef THUFUR_SVGA3D_SHADERS_H
#define THUFUR_SVGA3D_SHADERS_H
#include <stddef.h>
#include <stdint.h>

/* VMware SVGA3D_MAX_SIMULTANEOUS_SHADERS: live host programs per stage. */
#define THUFUR_SVGA3D_SHADER_SLOTS 20000

/*
 * Bounded shader compiler; shares the resource backend context.
 * Stage 0 = vertex, 1 = fragment, 2 = geometry (Metal only); IDs are host
 * slots, not guest shader IDs. The backend must validate its supported subset
 * before compilation. Return zero on success. Failed definition must preserve
 * the previous slot.
 */
typedef struct ThufurSVGA3DShaders {
    uint32_t size;
    int (*define)(void *, uint32_t slot, uint32_t stage,
                  const unsigned char *tokens, size_t bytes);
    int (*destroy)(void *, uint32_t slot, uint32_t stage);
} ThufurSVGA3DShaders;
#endif
