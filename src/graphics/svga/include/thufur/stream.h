#ifndef THUFUR_STREAM_H
#define THUFUR_STREAM_H
#include <stdint.h>

typedef struct ThufurStreamComponent {
    uint32_t source, slot, offset;
} ThufurStreamComponent;
typedef struct ThufurStreamPlan {
    uint32_t count, targets, strides[4];
    ThufurStreamComponent components[128];
} ThufurStreamPlan;
const char *thufur_stream_source(void);

/* Shared CPU/GPU records. Filled sizes belong to each buffer, independently
 * of context bindings; only synchronization/readback exposes them to the CPU.
 * Native callers validate resources/ranges and order bind/count/capture/auto.
 */
typedef struct ThufurStreamTargets {
    uint32_t mask, lengths[4], offsets[4];
} ThufurStreamTargets;
typedef struct ThufurStreamCount {
    uint64_t written, needed;
} ThufurStreamCount;
typedef struct ThufurStreamState {
    uint64_t cursor[4], written, needed;
    ThufurStreamCount additional[3];
} ThufurStreamState;
typedef struct ThufurStreamDraw {
    uint64_t begin[4];
    uint32_t vertices, first;
} ThufurStreamDraw;
#endif
