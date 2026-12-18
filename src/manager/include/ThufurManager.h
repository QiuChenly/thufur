#ifndef THUFUR_MANAGER_H
#define THUFUR_MANAGER_H
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

typedef struct ThufurManager ThufurManager;
// A lease's shared surface, opaque but for its host's accessor below.
typedef struct ThufurSurface ThufurSurface;
typedef struct {
    const ThufurSurface *surface;
    const uint8_t *data;
    size_t length;
    uint32_t width, height, stride;
    uint64_t sequence;
} ThufurFrame;

typedef struct {
    ThufurFrame image;
    uint32_t id;
    int32_t x, y;
    uint32_t primary;
    // Whether the guest turned the head off, so its black picture is no
    // signal rather than a black desktop.
    uint32_t off;
} ThufurFrameHead;
typedef struct {
    const ThufurFrameHead *heads;
    size_t count;
    const ThufurFrameHead *windows;
    size_t window_count;
    // The guest's pointer, or NULL: its image and head, its hot spot as x
    // and y, and whether the guest shows it as primary.
    const ThufurFrameHead *pointer;
    uint64_t sequence;
    int64_t x, y;
    uint64_t width, height;
} ThufurFrameSet;

#ifdef __APPLE__
// The local GUI registers the authenticated launcher before opening its
// library.
void thufur_register_launcher(int32_t (*launch)(int32_t, int32_t, int32_t,
                                                bool),
                              bool usb);
#endif

ThufurManager *thufur_manager_open(const char *library_path,
                                   const char *resources_json, char **error);
char *thufur_manager_request(ThufurManager *, const char *request_json);
void thufur_manager_free(ThufurManager *);
// Thread-safe wakeup only: do not call the manager synchronously from this
// callback. Pass NULL to unregister; on return no callback can still use the
// context.
void thufur_manager_set_callbacks(ThufurManager *,
                                  void (*frame_callback)(void *),
                                  void (*state_callback)(void *),
                                  void (*desktop_callback)(void *),
                                  void *context);
void thufur_string_free(char *);
// Immutable desktop snapshot with independent BGRA surface leases.
// Free only after the GPU has finished reading every head.
ThufurFrameSet *thufur_frame_acquire(ThufurManager *, const char *vm_id,
                                     uint64_t after_sequence);
void thufur_frame_free(ThufurFrameSet *);
// Independent copied BGRA pixels; surface is NULL and the source lease is
// released.
ThufurFrame *thufur_preview_acquire(ThufurManager *, const char *vm_id);
void thufur_preview_free(ThufurFrame *);
#ifdef __APPLE__
#include <IOSurface/IOSurface.h>
// The IOSurface behind a surface, or NULL for none, valid while the frame
// set holding the surface is.
IOSurfaceRef thufur_surface_iosurface(const ThufurSurface *);
// The USB HID keyboard usage of a Mac's virtual key code, which a key
// request takes, or -1 for a key the guest's keyboard lacks.
int32_t thufur_key_usage(uint16_t code);
#endif
// Starts dragging the guest drag behind `token` out of `view`, an NSView,
// for `event`, its NSEvent of a mouse drag, as file promises with `source`
// as their NSDraggingSource. Main thread only; false when the drag is gone.
bool thufur_desktop_drag_out(void *view, void *event, void *source,
                             uint64_t token);
#endif
