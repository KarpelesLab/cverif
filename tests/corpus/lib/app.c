/* Callers of library routines: the routines themselves are in the image without source. */
typedef unsigned int size_t;
void *memset(void *, int, size_t);
void *memcpy(void *restrict, const void *restrict, size_t);
size_t strlen(const char *);
char *strchr(const char *, int);

unsigned udiv(unsigned a, unsigned b) { return a / b; }
unsigned umod(unsigned a, unsigned b) { return a % b; }
int sdiv(int a, int b) { return a / b; }
int smod(int a, int b) { return a % b; }
unsigned long long shl64(unsigned long long a, int n) { return a << n; }
unsigned long long shr64(unsigned long long a, int n) { return a >> n; }
long long sar64(long long a, int n) { return a >> n; }
float fadd(float a, float b) { return a + b; }
int flt(float a, float b) { return a < b; }
void fill(char *p, int c, unsigned n) { memset(p, c, n); }
void copy(char *p, const char *q, unsigned n) { memcpy(p, q, n); }
unsigned len(const char *s) { return strlen(s); }
char *chr(const char *s, int c) { return strchr(s, c); }
int pop(unsigned x) { return __builtin_popcount(x); }
int plain(int a) { return a + 1; }
void _start(void) { for (;;) {} }
