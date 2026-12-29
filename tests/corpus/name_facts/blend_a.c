#include "blend.h"

CT uint32_t top_ba(SECRET uint32_t key)
{
    return blend(key, 1) + 1;
}
