uint thufur_pull_primitives(uint topology, uint vertices)
{
    switch (topology) {
    case 1:
        return vertices / 3u;
    case 2:
        return vertices;
    case 3:
        return vertices / 2u;
    case 4:
        return vertices > 1u ? vertices - 1u : 0u;
    case 5:
    case 6:
        return vertices > 2u ? vertices - 2u : 0u;
    case 7:
        return vertices / 4u;
    case 8:
        return vertices > 3u ? vertices - 3u : 0u;
    case 9:
        return vertices / 6u;
    case 10:
        return vertices >= 6u ? (vertices - 4u) / 2u : 0u;
    default:
        return topology >= 11u && topology <= 42u ? vertices / (topology - 10u)
                                                  : 0u;
    }
}
uint thufur_pull_index(uint topology, uint at, uint step, uint primitives)
{
    uint primitive = at / step, lane = at % step;
    switch (topology) {
    case 2:
        return primitive;
    case 3:
        return primitive * 2u + lane % 2u;
    case 4:
        return primitive + lane % 2u;
    case 5:
        return primitive +
               (((primitive & 1u) != 0u && lane != 0u) ? 3u - lane : lane);
    case 6:
        return lane == 2u ? 0u : primitive + lane + 1u;
    case 7:
        return primitive * 4u + min(lane, 3u);
    case 8:
        return primitive + min(lane, 3u);
    case 9:
        return at;
    case 10: {
        uint b = primitive * 2u;
        uint previous = primitive == 0u ? 1u : b - 2u;
        uint next = primitive + 1u == primitives ? b + 5u : b + 6u;
        uint even[] = {b, previous, b + 2u, next, b + 4u, b + 3u};
        uint odd[] = {b, b + 3u, b + 4u, next, b + 2u, previous};
        return (primitive & 1u) == 0u ? even[lane] : odd[lane];
    }
    default:
        return topology >= 11u && topology <= 42u
                   ? primitive * (topology - 10u) + min(lane, topology - 11u)
                   : at;
    }
}

uint thufur_pull_width(uint topology)
{
    return topology >= 11u && topology <= 42u   ? topology - 10u
           : topology == 2u                     ? 1u
           : (topology == 3u || topology == 4u) ? 2u
           : (topology == 1u || topology == 5u || topology == 6u) ? 3u
           : (topology == 7u || topology == 8u)                   ? 4u
                                                                  : 6u;
}
