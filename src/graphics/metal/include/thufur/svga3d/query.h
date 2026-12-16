#ifndef THUFUR_SVGA3D_QUERY_H
#define THUFUR_SVGA3D_QUERY_H
#include <stdint.h>
#include "thufur/stream.h"

/* Count samples passing raster tests on subsequent draws. Select UINT32_MAX
 * to disable counting. Read drains work and consumes the accumulated count.
 * Device context slots are independent; reset discards all pending queries. */
#define THUFUR_QUERY_CONTEXTS 256 /* VMware SVGA3D_HB_MAX_CONTEXT_IDS. */
#define THUFUR_QUERY_DRAWS 64
#define THUFUR_TIMESTAMP_HZ UINT64_C(1000000000)
typedef struct ThufurSVGA3DQuery {
    uint32_t size;
    int (*select)(void *, uint32_t context);
    int (*read)(void *, uint32_t context, uint64_t *samples);
} ThufurSVGA3DQuery;
/* Same order as SVGADXPipelineStatisticsQueryResult. Unsupported shader
 * stages contribute zero; all counters are accumulated after GPU retirement. */
enum {
    THUFUR_STAT_IA_VERTICES,
    THUFUR_STAT_IA_PRIMITIVES,
    THUFUR_STAT_VS_INVOCATIONS,
    THUFUR_STAT_GS_INVOCATIONS,
    THUFUR_STAT_GS_PRIMITIVES,
    THUFUR_STAT_CLIP_INVOCATIONS,
    THUFUR_STAT_CLIP_PRIMITIVES,
    THUFUR_STAT_PS_INVOCATIONS,
    THUFUR_STAT_HS_INVOCATIONS,
    THUFUR_STAT_DS_INVOCATIONS,
    THUFUR_STAT_CS_INVOCATIONS,
    THUFUR_STAT_COUNT,
};
typedef struct ThufurPipelineStatistics {
    uint64_t values[THUFUR_STAT_COUNT];
} ThufurPipelineStatistics;
/* Snapshots cut an interval without waiting. Poll returns 1 pending, 0 ready,
 * or a negative failure; release owns every buffer referenced by the cut. */
typedef struct ThufurSVGA3DQuerySnapshot {
    uint32_t size;
    int (*take)(void *, uint32_t context, void *stream, void **snapshot);
    int (*poll)(void *, void *snapshot, uint64_t *samples,
                ThufurStreamState *stream);
    void (*release)(void *, void *snapshot);
    /* An ordered GPU marker; poll returns its completion timestamp in ns. */
    int (*timestamp)(void *, void **snapshot);
    int (*select_statistics)(void *, uint32_t context, uint32_t pixel);
    int (*statistics)(void *, void *snapshot, ThufurPipelineStatistics *);
} ThufurSVGA3DQuerySnapshot;
#endif
