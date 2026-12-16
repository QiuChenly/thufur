#include <metal_interpolate>
#if THUFUR_SUPERSAMPLE || THUFUR_SAMPLE_FREQUENCY
#define THUFUR_SAMPLE_ID , uint thufur_sample [[sample_id]]
#define THUFUR_DEPTH_SAMPLE_ID
#define THUFUR_SAMPLE_INDEX thufur_sample
#else
#define THUFUR_SAMPLE_ID
#define THUFUR_DEPTH_SAMPLE_ID , uint thufur_sample [[sample_id]]
#define THUFUR_SAMPLE_INDEX 0u
#endif
/* Supersampling runs a pixel-frequency shader once per covered sample, of
 * which only the first commits. */
#if THUFUR_SUPERSAMPLE && !THUFUR_SAMPLE_FREQUENCY
#define THUFUR_UAV_INACTIVE(coverage) (thufur_sample != ctz(coverage))
#else
#define THUFUR_UAV_INACTIVE(coverage) false
#endif

#if THUFUR_SUPERSAMPLE
#define THUFUR_EVALUATE(value, method)                                         \
    value.interpolate_at_sample(thufur_sample)
#define THUFUR_INTERPOLATION(normal, sample) sample
#define THUFUR_POSITION(location)                                              \
    input.thufur_position.interpolate_at_sample(thufur_sample)
#else
#define THUFUR_EVALUATE(value, method) value.method
#define THUFUR_INTERPOLATION(normal, sample) normal
#define THUFUR_POSITION(location)                                              \
    input.thufur_position.interpolate_at_##location()
#endif
