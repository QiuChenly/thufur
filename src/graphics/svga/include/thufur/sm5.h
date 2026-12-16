#ifndef THUFUR_SM5_H
#define THUFUR_SM5_H
#include "thufur/svga3d/sm5.h"
#include <stdbool.h>

const char *thufur_indirect_source(void);
const char *thufur_indirect_header_source(void);
bool thufur_sm5_sampler_valid(const ThufurSM5Sampler *);

#endif
