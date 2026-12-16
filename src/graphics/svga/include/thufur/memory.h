#ifndef THUFUR_MEMORY_PLAN_H
#define THUFUR_MEMORY_PLAN_H
#include <stdint.h>
#include <stdbool.h>
uint64_t thufur_working_set_bytes(void);
uint64_t thufur_transient_bytes(void);
bool thufur_resource_fits(uint64_t budget, uint64_t resident, uint64_t replaced,
                          uint64_t bytes);
#endif
