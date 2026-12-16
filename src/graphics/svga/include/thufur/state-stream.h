#ifndef THUFUR_STATE_STREAM_H
#define THUFUR_STATE_STREAM_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <errno.h>
#include <string.h>

/* One build's device-owned stream. The transport transfers complete spans,
 * returns zero or a negative error, and never retains borrowed storage.
 * Pixel tiles can stream directly into bounded host compression buffers. */
typedef struct ThufurStateStream {
    void *opaque;
    int (*read)(void *, uint8_t *, size_t);
    int (*write)(void *, const uint8_t *, size_t);
    bool loading;
    int error;
} ThufurStateStream;

static inline size_t thufur_state_read(ThufurStateStream *f, void *data,
                                       size_t bytes)
{
    if (!f->error && bytes) {
        int result = f->read(f->opaque, data, bytes);
        f->error = result < 0 ? result : result ? -EIO : 0;
    }
    return f->error ? 0 : bytes;
}

static inline void thufur_state_write(ThufurStateStream *f, const void *data,
                                      size_t bytes)
{
    if (!f->error && bytes) {
        int result = f->write(f->opaque, data, bytes);
        f->error = result < 0 ? result : result ? -EIO : 0;
    }
}

static inline uint64_t thufur_state_get(ThufurStateStream *f, unsigned bytes)
{
    uint8_t data[8] = {0};
    uint64_t value = 0;
    if (thufur_state_read(f, data, bytes) != bytes) {
        return 0;
    }
    for (unsigned i = 0; i < bytes; i++) {
        value = value << 8 | data[i];
    }
    return value;
}

static inline void thufur_state_put(ThufurStateStream *f, uint64_t value,
                                    unsigned bytes)
{
    uint8_t data[8];
    for (unsigned i = 0; i < bytes; i++) {
        data[bytes - i - 1] = value >> (i * 8);
    }
    thufur_state_write(f, data, bytes);
}

#define THUFUR_STATE_INTEGER(bits)                                             \
    static inline void thufur_state_u##bits(ThufurStateStream *f,              \
                                            void *values, size_t count)        \
    {                                                                          \
        uint8_t *at = values;                                                  \
        for (size_t i = 0; i < count && !f->error; i++) {                      \
            uint##bits##_t value;                                              \
            if (f->loading) {                                                  \
                value = thufur_state_get(f, sizeof(value));                    \
                if (!f->error) {                                               \
                    memcpy(at, &value, sizeof(value));                         \
                }                                                              \
            } else {                                                           \
                memcpy(&value, at, sizeof(value));                             \
                thufur_state_put(f, value, sizeof(value));                     \
            }                                                                  \
            at += sizeof(value);                                               \
        }                                                                      \
    }
THUFUR_STATE_INTEGER(16)
THUFUR_STATE_INTEGER(32)
THUFUR_STATE_INTEGER(64)
#undef THUFUR_STATE_INTEGER

#endif
