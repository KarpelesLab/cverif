typedef unsigned (*transform_fn)(unsigned);

unsigned apply(unsigned value, transform_fn transform);
unsigned first(unsigned value);
unsigned second(unsigned value);

static unsigned step(unsigned value)
{
    return value + 1;
}
