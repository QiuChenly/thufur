#include <metal_stdlib>
using namespace metal;

/* A completed primary, as the host's surface shows it: BGRA, opaque. */
kernel void display_scanout(texture2d<half, access::read> source [[texture(0)]],
                            texture2d<half, access::write> target
                            [[texture(1)]],
                            uint2 position [[thread_position_in_grid]])
{
    target.write(half4(source.read(position).rgb, 1), position);
}

/* A window head keeps the window's alpha: its rounded corners, rim and
 * shadow-margin are transparent, and macOS composites them. */
kernel void display_scanout_window(texture2d<half, access::read> source
                                   [[texture(0)]],
                                   texture2d<half, access::write> target
                                   [[texture(1)]],
                                   uint2 position [[thread_position_in_grid]])
{
    target.write(source.read(position), position);
}
