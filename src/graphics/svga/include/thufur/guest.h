#ifndef THUFUR_GUEST_H
#define THUFUR_GUEST_H
#include "thufur/device.h"

/* DX formats with identical storage share the established native allocation.
 * Object tables retain the guest format for view interpretation. */
uint32_t thufur_surface_storage_format(uint32_t format);
bool thufur_surface_gather_format(uint32_t format);
bool thufur_surface_view_compatible(uint32_t resource, uint32_t view);
bool thufur_uav_cast_storage(uint32_t format);
/* NV12 Y/UV plane selected by a typed view, or -1 for an incompatible view. */
int thufur_nv12_plane(uint32_t view);
bool thufur_surface_copy_compatible(uint32_t source, uint32_t target);
bool thufur_surface_typeless(uint32_t format);
/* SM5 return type for a supported typed UAV format, or zero. */
uint32_t thufur_typed_uav_format(uint32_t format);
#endif
