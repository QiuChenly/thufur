#ifndef THUFUR_SVGA3D_PIPELINE_H
#define THUFUR_SVGA3D_PIPELINE_H
#include <stdint.h>
#include "thufur/state-stream.h"

typedef struct ThufurPipelineLease {
    uint32_t context, slot, kind;
} ThufurPipelineLease;

/* Preparation records compiler results without executing GPU work, and
 * starts the builds it needs without waiting for them. `built` counts the
 * builds the preparations started that have not finished. Each
 * context owns bounded slots; draws borrow a selected lease and retain its
 * actual immutable pipelines. A failed preparation preserves the previous
 * value of that slot. */
typedef struct ThufurSVGA3DPipelines {
    uint32_t size;
    int (*begin)(void *, const ThufurPipelineLease *);
    int (*end)(void *, uint32_t accept);
    void (*release)(void *, uint32_t context, uint32_t slot);
    int (*state)(void *, uint32_t context, ThufurStateStream *);
    int (*compute)(void *, void *shader, void (*notify)(void *), void *);
    int (*select)(void *, uint32_t context, uint32_t slot);
    int (*built)(void *);
} ThufurSVGA3DPipelines;
#endif
