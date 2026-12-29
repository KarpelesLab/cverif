#include "blend.h"

CT uint32_t top_bb(SECRET uint32_t key)
{
    return blend(key, 2) - 1;
}
