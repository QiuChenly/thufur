#ifndef THUFUR_SVGA3D_DEPTH_TEXTURES_H
#define THUFUR_SVGA3D_DEPTH_TEXTURES_H
#include <stdint.h>

/* Snapshot native depth into a (D,D,D,1) sampling view at the same ID.
 * Comparison D32 retains its ordered code in R and raw normalized depth in
 * G/B. The depth/stencil attachment stays
 * authoritative. Call before each consuming draw; views and their handles are
 * not saved. compare=1 enables the ordinary depth view's implicit LEQUAL
 * comparison; compare=0 retains raw depth sampling. Metal also accepts
 * compare=2 for a DX (D,0,0,1) view without implicit comparison. */
typedef struct ThufurSVGA3DDepthTextures {
    uint32_t size;
    int (*prepare)(void *, uint32_t sid, uint32_t compare);
} ThufurSVGA3DDepthTextures;
#endif
