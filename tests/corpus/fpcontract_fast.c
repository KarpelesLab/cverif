/* -ffp-contract=fast (GCC's default in the GNU modes): a product may be fused with any sum
 * or difference it flows into, whether it is written there or not.  GCC fuses a product
 * all of whose uses are sums or differences in the same block.  Each function below may be
 * compiled either way; with -ffp-contract=on or off the products that are not operands as
 * written are rounded. */

float across(float a, float b, float c)
{
    float t = a * b;
    return t + c;
}

float rsub(float a, float b, float c)
{
    float t = a * b;
    return c - t;
}

float sub(float a, float b, float c)
{
    float t = a * b;
    return t - c;
}

/* Negated products: VFNMA, VFMS. */
float neg_sub(float a, float b, float c)
{
    float t = -(a * b);
    return t - c;
}

float neg_add(float a, float b, float c)
{
    float t = -(a * b);
    return t + c;
}

float neg_later(float a, float b, float c)
{
    float t = a * b;
    return -t - c;
}

float neg_operand(float a, float b, float c)
{
    float t = -a * b;
    return t + c;
}

float square(float a, float c)
{
    float t = a * a;
    return t + c;
}

/* A cast to the product's own type changes nothing. */
float cast(float a, float b, float c) { return (float)(a * b) + c; }

/* A division by a power of two is a product by its reciprocal. */
float half(float a, float c) { return a / 2.0f + c; }

/* Through a function the compiler inlines. */
static inline float mul(float a, float b) { return a * b; }
float inlined(float a, float b, float c) { return mul(a, b) + c; }

/* Used more than once, each use a sum or difference: fused into each. */
float twice(float a, float b, float c, float d)
{
    float t = a * b;
    return (t + c) * (t - d);
}

/* Two products: one is fused, the other one rounded. */
float both(float a, float b, float c, float d)
{
    float t = a * b;
    float u = c * d;
    return t + u;
}

float both_sub(float a, float b, float c, float d)
{
    float t = a * b;
    float u = c * d;
    return t - u;
}

/* A fused sum that is an operand of the next product. */
float chained(float a, float b, float c, float d)
{
    float t = a * b;
    float u = t + c;
    return u * d + a;
}

/* Not fused by GCC: the product has a use that is no sum (it is stored), is added to
 * itself, or is used in another block. */
float stored(float a, float b, float c, float *o)
{
    float t = a * b;
    *o = t;
    return t + c;
}

float doubled(float a, float b)
{
    float t = a * b;
    return t + t;
}

float branches(float a, float b, float c, int k)
{
    float t = a * b;
    if (k)
        return t + c;
    return t - c;
}

/* Some products fused and some not, in one function. */
float some(float a, float b, float c, float *o)
{
    float t = a * b;
    float u = a * c;
    *o = u;
    return (t + c) + (u + b);
}

float poly(float x)
{
    float z = x * x;
    float w = z * z;
    float r = 0.5f + w * 0.25f;
    float v = z + r;
    return v * z;
}

/* `t + t` is the product by two, which GCC fuses with the sum. */
float by_two(float a, float b, float c)
{
    float t = a * b;
    float u = t + t;
    float w = b * c;
    return u + w;
}

/* The fused value decides a branch and is returned: one evaluation, one value. */
float pick(float a, float b, float c)
{
    float t = a * b;
    float u = t + c;
    if (u > 1.0f)
        return u;
    return 0.0f;
}

float sum(const float *x, const float *y, int n)
{
    float s = 0;
    for (int i = 0; i < n; i++) {
        float t = x[i] * y[i];
        s += t;
    }
    return s;
}

/* The kernel of musl's tanf: products named in one statement and added in another. */
static const float T[] = {
    0x15554d3418c99f.0p-54, 0x1112fd38999f72.0p-55, 0x1b54c91d865afe.0p-57,
    0x191df3908c33ce.0p-58, 0x185dadfcecf44e.0p-61, 0x1362b9bf971bcd.0p-59,
};

float kernel(float x, int odd)
{
    float z, r, w, s, u, v;
    z = x * x;
    r = T[4] + z * T[5];
    u = T[2] + z * T[3];
    w = z * z;
    s = z * x;
    v = T[0] + z * T[1];
    u = v + w * u;
    r = (x + s * u) + (s * w) * r;
    if (odd)
        return -1.0f / r;
    return r;
}

double d_across(double a, double b, double c)
{
    double t = a * b;
    return t + c;
}

double d_rsub(double a, double b, double c)
{
    double t = a * b;
    return c - t;
}

double d_neg(double a, double b, double c)
{
    double t = -(a * b);
    return t - c;
}
