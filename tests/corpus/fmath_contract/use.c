/* Callers of fabs, fmax and fmin whose routines the image has without source: the shape of
 * issue #275 (a fuel gauge's state of charge clamped to [0, 1]) and one use of each of the
 * other forms. */
float fabsf(float);
float fmaxf(float, float);
float fminf(float, float);
double fabs(double);
double fmax(double, double);
double fmin(double, double);
long double fabsl(long double);
long double fmaxl(long double, long double);
long double fminl(long double, long double);

struct fg { float soc; float err; };

void set_soc(struct fg *g, float soc) {
    soc = fmaxf(0.0f, fminf(soc, 1.0f));
    g->soc = soc;
}

float interpolate(float a, float b, float t) {
    if (fabsf(b - a) < 0.001f) return a;
    return t;
}

float mag(float a) { return fabsf(a); }
double dclamp(double x) { return fmax(0.0, fmin(x, 1.0)); }
double dmag(double x) { return fabs(x); }
long double lclamp(long double x) { return fmaxl(0.0L, fminl(x, 1.0L)); }
long double lmag(long double x) { return fabsl(x); }
