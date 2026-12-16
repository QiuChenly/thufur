#ifndef THUFUR_SHADER_METAL_H
#define THUFUR_SHADER_METAL_H

#include <stddef.h>
#include <stdint.h>
#include "thufur/shader-info.h"

/* The Metal Shading Language translation of a shader, with its reflection.
 * Returns owned NUL-terminated MSL or NULL on rejection. Input and writable
 * metadata are disjoint. Release the result with thufur_shader_metal_release.
 */
char *thufur_shader_metal_stream(const unsigned char *input, size_t bytes,
                                 uint32_t stage, uint32_t stream,
                                 ThufurShaderInfo *info);
/* Returns `source` with `entry` as its only entry point and without the
 * functions and types that entry point never reaches, owned and released the
 * same way: what a library for that entry point compiles from. */
char *thufur_shader_metal_entry(const char *source, const char *entry);
void thufur_shader_metal_release(char *source);

#endif
