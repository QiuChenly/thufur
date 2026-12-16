#include <metal_stdlib>
using namespace metal;

kernel void copy_fill(device uint *destination [[buffer(0)]],
                      constant uint &pattern [[buffer(1)]],
                      uint index [[thread_position_in_grid]])
{
    destination[index] = pattern;
}

struct CopyWrite {
    ulong offset;
    uint value;
    uint padding;
};

kernel void copy_write(device uint *destination [[buffer(0)]],
                       const device CopyWrite *writes [[buffer(1)]],
                       uint index [[thread_position_in_grid]])
{
    destination[writes[index].offset / sizeof(uint)] = writes[index].value;
}
