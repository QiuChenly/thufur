#ifndef THUFUR_SVGA3D_STREAM_H
#define THUFUR_SVGA3D_STREAM_H
#include "thufur/stream.h"
#include <stdbool.h>

typedef struct ThufurSVGA3DStream {
    uint32_t size;
    int (*buffer)(void *, uint32_t bytes, const void *initial, void **handle,
                  void **data);
    void (*release_buffer)(void *, void *);
    int (*filled)(void *, void *, uint64_t *, bool write);
    void *(*context)(void *, const ThufurStreamState *);
    void (*release_context)(void *, void *);
    int (*state)(void *, void *, ThufurStreamState *);
    int (*bind)(void *, void *, const ThufurStreamTargets *,
                void *const buffers[4]);
    int (*sync)(void *);
    /* Full overwrite of a cached input with no GPU writers or SO binding.
     * Success consumes the old handle; pending readers retain its storage.
     * Failure leaves the old handle and bytes unchanged. */
    int (*replace_buffer)(void *, void *old, void **handle, void **data);
    /* Queue-ordered copy of count elements of unit bytes at offset into the
     * first rows of a typed-buffer view image `width` elements wide; the rest
     * of a partial last row becomes zero. Nonzero leaves the view for the
     * CPU upload, including formats that upload converts. */
    int (*copy_view)(void *, void *handle, uint64_t offset, uint32_t sid,
                     uint32_t width, uint32_t count, uint32_t unit);
} ThufurSVGA3DStream;
#endif
