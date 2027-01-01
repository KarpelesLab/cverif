typedef unsigned (*transform_fn)(unsigned);

__attribute__((noinline))
unsigned apply(unsigned value, transform_fn transform)
{
    return transform(value);
}
