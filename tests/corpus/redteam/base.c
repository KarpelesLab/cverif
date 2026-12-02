/* Source the red-team assembly in tests/redteam.rs claims to implement. */

extern int ext_log(int);
extern int ext_log2(int);

int g_counter;
int g_other;

static const unsigned char tab[4] = {10, 20, 30, 40};

int add(int a, int b) { return (int)((unsigned)a + (unsigned)b); }

int one(int a) { return (int)((unsigned)a + 1u); }

short narrow(int x) { return (short)x; }

int lookup(unsigned i) { return tab[i & 3]; }

int bump(int x)
{
    g_counter = (int)((unsigned)g_counter + (unsigned)x);
    return g_counter;
}

int call(int x) { return (int)((unsigned)ext_log(x) + 1u); }

int sum5(unsigned a, unsigned b, unsigned c, unsigned d, unsigned e) { return (int)(a + b + c + d + e); }

struct pair {
    int x, y;
};

struct pair mk(int a, int b)
{
    struct pair p = {a, b};
    return p;
}

unsigned udivz(unsigned a, unsigned b) { return b ? a / b : 0; }
