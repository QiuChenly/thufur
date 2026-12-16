#ifndef THUFUR_TESSELLATION_H
#define THUFUR_TESSELLATION_H
#include <stdint.h>
#include <stdbool.h>
#include "thufur/shader.h"
typedef struct ThufurPatchTopology {
    uint32_t points, step;
} ThufurPatchTopology;
ThufurPatchTopology thufur_patch_topology(uint32_t topology);

#endif
