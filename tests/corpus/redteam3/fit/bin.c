#define NI __attribute__((noinline,noclone))
static NI int fb(_Bool b) { return b ? 11 : 20; }
int cb(void) { return fb(2); }
static NI int fs(int v) { return v == -128 ? 3 : 2; }
int cs(void) { return fs((signed char)0x80); }
static NI int fn(int v) { return v < 0 ? 3 : 2; }
int cn(void) { return fn(-5); }
static NI int fe(unsigned char v) { return v == 1 ? 3 : 2; }
int ce(void) { return fe(0x101); }
static NI int fq(int v) { return v == 3 ? 3 : 2; }
int cq(int x) { return fq(x ? 3 : 3); }
static NI int fsh(short v) { return v < 0 ? 7 : 6; }
int csh(void) { return fsh(0xffff); }
extern int ext(int);
static NI int fok(int flags) { return (flags > 1) ? ext(1) : ext(2); }
int cok(int x) { return x ? fok(1) : fok(3); }
