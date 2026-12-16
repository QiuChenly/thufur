#ifndef THUFUR_SVGA3D_BACKEND_H
#define THUFUR_SVGA3D_BACKEND_H

#include <stdint.h>

/*
 * The host's render backend; never selected by guest input.
 * Calls are synchronous under the host's device lock.
 * All allocations stay module-owned.
 *
 * What a backend can do is what these queries report, and the device offers
 * the guest only what they allow: ThufurSVGATargets.maximum, the color
 * targets one draw binds; ThufurSVGAMultisample.counts, the sample counts
 * each format renders at; ThufurSVGA3DMipStorage.compressed, the block
 * compressed formats it stores; ThufurSVGA3DSegment.limit, the largest
 * segment the CPU and GPU share, zero without unified memory;
 * ThufurSVGA3DSpaces.window_bits, binding_tier and format_features, tiled
 * resources, the D3D12 resource binding tier and what each format's D3D12
 * resources do. Other device checks a backend makes choose
 * between its own ways of drawing the same result.
 */
typedef struct ThufurSVGA3DBackend {
    uint32_t size;
    void *(*create)(uint64_t image_budget, uint32_t *selftest_output_bytes);
    void (*reset)(void *context);
    void (*destroy)(void *context);
    void (*surface_destroy)(void *context, uint32_t sid);
    /* Resource/query storage, including cache realizations. */
    uint64_t (*allocated_bytes)(void *context);
} ThufurSVGA3DBackend;

/*
 * Where the backend reports an error or warning for the machine's log, which
 * the host sets before creating a context through the module's
 * thufur_svga3d_set_report. Without one, reports go to standard error.
 */
enum { THUFUR_REPORT_WARNING = 0, THUFUR_REPORT_ERROR = 1 };
typedef void (*ThufurReport)(int severity, const char *message,
                             const char *detail);

#endif
