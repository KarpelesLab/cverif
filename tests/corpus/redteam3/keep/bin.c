extern void ext(void);
extern void *memcpy(void *, const void *, unsigned);
int *G; unsigned GI; struct S { int *q; int n; } GS;
void kb(int *p) { G = p + 1; }
void kc(int *p) { *(int **)&G = p; }
void kd(int *p) { struct S s; s.n = 0; s.q = p; GS = s; }
static int *id(int *p) { return p; }
void ke(int *p) { G = id(p); }
void kg(int *p) { if (*p) G = p; }
void ki(int *p) { GI = (unsigned)p; }
void kj(int *p) { memcpy(&G, &p, sizeof p); }
void kk(int *p, int n) { if (n) kk(p, n - 1); else G = p; }
void kl2(int **out, int *p) { *out = p; }
void kl(int *p) { kl2(&G, p); }
void km(int *p) { int **pp = &G; *pp = p; }
void ko(int *p) { G = *p ? p : 0; }
void kp(int *p) { G = p++; }
void kq(int *p) { int *a = p; int *b = a; G = b; }
void kr(int *p) { int *arr[1] = {p}; G = arr[0]; }
void ks(int *p) { int *q; for (q = p; q < p + 1; q++) G = q; }
void kt(int *p) { int *q; int **pp = &q; q = p; G = *pp; }
void kok(int *p) { *p += 1; }
int cb(void) { int x = 1; kb(&x); ext(); return 1; }
int cc(void) { int x = 1; kc(&x); ext(); return 1; }
int cd(void) { int x = 1; kd(&x); ext(); return 1; }
int ce(void) { int x = 1; ke(&x); ext(); return 1; }
int cg(void) { int x = 1; kg(&x); ext(); return 1; }
int ci(void) { int x = 1; ki(&x); ext(); return 1; }
int cj(void) { int x = 1; kj(&x); ext(); return 1; }
int cl(void) { int x = 1; kl(&x); ext(); return 1; }
int cm(void) { int x = 1; km(&x); ext(); return 1; }
int co(void) { int x = 1; ko(&x); ext(); return 1; }
int cp(void) { int x = 1; kp(&x); ext(); return 1; }
int cq(void) { int x = 1; kq(&x); ext(); return 1; }
int cr(void) { int x = 1; kr(&x); ext(); return 1; }
int cs(void) { int x = 1; ks(&x); ext(); return 1; }
int ct(void) { int x = 1; kt(&x); ext(); return 1; }
int cok(void) { int x = 1; kok(&x); ext(); return 2; }
int ck(void) { int x = 1; kk(&x, 3); ext(); return 1; }
