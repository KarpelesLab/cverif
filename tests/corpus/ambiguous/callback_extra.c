#include "step.h"

unsigned tagged(transform_fn transform, unsigned tag);

unsigned first(unsigned value)
{
    return tagged((transform_fn)&step, 7);
}

unsigned numeric(transform_fn transform)
{
    return tagged(transform, 0x10011u);
}
