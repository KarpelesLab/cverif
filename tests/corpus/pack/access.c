/* Members read and written through structures laid out under `#pragma pack`: the binary
   reads each at the offset its compiler gave it.  Built with -DWRONG, the structures of the
   first part are laid out under another limit than the source read without it says. */
#include <stdint.h>

/* (The structures of issue #186.) */
#ifdef WRONG
#pragma pack(push, 2)
#else
#pragma pack(push, 1)
#endif
typedef struct { uint8_t a[3]; uint64_t n; const uint8_t *p; uint8_t b; } P;
#pragma pack(pop)
typedef struct { uint32_t x; P p; int t; } C;
int get_t(const C *c) { return c->t; }
const uint8_t *get_p(const C *c) { return c->p.p; }
uint64_t get_n(const C *c) { return c->p.n; }
void set_n(C *c, uint64_t n) { c->p.n = n; }
void set_b(P *p, uint8_t b) { p->b = b; }
unsigned size_p(void) { return sizeof(P) * 256 + _Alignof(P); }

/* A structure packed to two bytes in one packed to four. */
#ifdef WRONG
#pragma pack(4)
#else
#pragma pack(2)
#endif
struct In { char c; long long l; short s; };
#pragma pack(4)
struct Out { char c; struct In in[2]; double d; char e; int *q; };
#pragma pack()
long long in_l(const struct Out *o, unsigned i) { return o->in[i & 1].l; }
double out_d(const struct Out *o) { return o->d; }
int out_q(const struct Out *o) { return *o->q; }
void out_s(struct Out *o, short s) { o->in[1].s = s; }
struct Out out_copy(const struct Out *o) { return *o; }

/* Bit-fields: under the pragma they follow each other bit by bit, whatever its limit. */
#pragma pack(1)
struct A1 { char c; int a : 3; int b : 30; char d; };
char A1_c(const struct A1 *p) { return p->c; }
void A1_set_c(struct A1 *p, char v) { p->c = v; }
int A1_a(const struct A1 *p) { return p->a; }
void A1_set_a(struct A1 *p, int v) { p->a = v; }
int A1_b(const struct A1 *p) { return p->b; }
void A1_set_b(struct A1 *p, int v) { p->b = v; }
char A1_d(const struct A1 *p) { return p->d; }
void A1_set_d(struct A1 *p, char v) { p->d = v; }
struct B1 { char c; int a : 26; int b : 7; short s : 10; char d; };
char B1_c(const struct B1 *p) { return p->c; }
void B1_set_c(struct B1 *p, char v) { p->c = v; }
int B1_a(const struct B1 *p) { return p->a; }
void B1_set_a(struct B1 *p, int v) { p->a = v; }
int B1_b(const struct B1 *p) { return p->b; }
void B1_set_b(struct B1 *p, int v) { p->b = v; }
short B1_s(const struct B1 *p) { return p->s; }
void B1_set_s(struct B1 *p, short v) { p->s = v; }
char B1_d(const struct B1 *p) { return p->d; }
void B1_set_d(struct B1 *p, char v) { p->d = v; }
struct C1 { char c; long long a : 40; int b : 20; char d; };
char C1_c(const struct C1 *p) { return p->c; }
void C1_set_c(struct C1 *p, char v) { p->c = v; }
long long C1_a(const struct C1 *p) { return p->a; }
void C1_set_a(struct C1 *p, long long v) { p->a = v; }
int C1_b(const struct C1 *p) { return p->b; }
void C1_set_b(struct C1 *p, int v) { p->b = v; }
char C1_d(const struct C1 *p) { return p->d; }
void C1_set_d(struct C1 *p, char v) { p->d = v; }
struct D1 { char c : 3; int  : 0; char e : 2; short  : 0; int b : 9; char d; };
char D1_c(const struct D1 *p) { return p->c; }
void D1_set_c(struct D1 *p, char v) { p->c = v; }
char D1_e(const struct D1 *p) { return p->e; }
void D1_set_e(struct D1 *p, char v) { p->e = v; }
int D1_b(const struct D1 *p) { return p->b; }
void D1_set_b(struct D1 *p, int v) { p->b = v; }
char D1_d(const struct D1 *p) { return p->d; }
void D1_set_d(struct D1 *p, char v) { p->d = v; }
struct E1 { short a : 9; short b : 9; char x : 5; int y : 27; int w : 5; };
short E1_a(const struct E1 *p) { return p->a; }
void E1_set_a(struct E1 *p, short v) { p->a = v; }
short E1_b(const struct E1 *p) { return p->b; }
void E1_set_b(struct E1 *p, short v) { p->b = v; }
char E1_x(const struct E1 *p) { return p->x; }
void E1_set_x(struct E1 *p, char v) { p->x = v; }
int E1_y(const struct E1 *p) { return p->y; }
void E1_set_y(struct E1 *p, int v) { p->y = v; }
int E1_w(const struct E1 *p) { return p->w; }
void E1_set_w(struct E1 *p, int v) { p->w = v; }
struct F1 { char c; unsigned a : 31; unsigned b : 2; long long l : 33; char d; };
char F1_c(const struct F1 *p) { return p->c; }
void F1_set_c(struct F1 *p, char v) { p->c = v; }
unsigned F1_a(const struct F1 *p) { return p->a; }
void F1_set_a(struct F1 *p, unsigned v) { p->a = v; }
unsigned F1_b(const struct F1 *p) { return p->b; }
void F1_set_b(struct F1 *p, unsigned v) { p->b = v; }
long long F1_l(const struct F1 *p) { return p->l; }
void F1_set_l(struct F1 *p, long long v) { p->l = v; }
char F1_d(const struct F1 *p) { return p->d; }
void F1_set_d(struct F1 *p, char v) { p->d = v; }
struct G1 { int a : 1; long long l; int b : 17; short s; };
int G1_a(const struct G1 *p) { return p->a; }
void G1_set_a(struct G1 *p, int v) { p->a = v; }
long long G1_l(const struct G1 *p) { return p->l; }
void G1_set_l(struct G1 *p, long long v) { p->l = v; }
int G1_b(const struct G1 *p) { return p->b; }
void G1_set_b(struct G1 *p, int v) { p->b = v; }
short G1_s(const struct G1 *p) { return p->s; }
void G1_set_s(struct G1 *p, short v) { p->s = v; }
struct I1 { char c; short a : 15; short b : 2; char q : 7; char r : 2; int e : 25; int f : 25; };
char I1_c(const struct I1 *p) { return p->c; }
void I1_set_c(struct I1 *p, char v) { p->c = v; }
short I1_a(const struct I1 *p) { return p->a; }
void I1_set_a(struct I1 *p, short v) { p->a = v; }
short I1_b(const struct I1 *p) { return p->b; }
void I1_set_b(struct I1 *p, short v) { p->b = v; }
char I1_q(const struct I1 *p) { return p->q; }
void I1_set_q(struct I1 *p, char v) { p->q = v; }
char I1_r(const struct I1 *p) { return p->r; }
void I1_set_r(struct I1 *p, char v) { p->r = v; }
int I1_e(const struct I1 *p) { return p->e; }
void I1_set_e(struct I1 *p, int v) { p->e = v; }
int I1_f(const struct I1 *p) { return p->f; }
void I1_set_f(struct I1 *p, int v) { p->f = v; }
#pragma pack(2)
struct A2 { char c; int a : 3; int b : 30; char d; };
char A2_c(const struct A2 *p) { return p->c; }
int A2_a(const struct A2 *p) { return p->a; }
int A2_b(const struct A2 *p) { return p->b; }
char A2_d(const struct A2 *p) { return p->d; }
struct B2 { char c; int a : 26; int b : 7; short s : 10; char d; };
char B2_c(const struct B2 *p) { return p->c; }
int B2_a(const struct B2 *p) { return p->a; }
int B2_b(const struct B2 *p) { return p->b; }
short B2_s(const struct B2 *p) { return p->s; }
char B2_d(const struct B2 *p) { return p->d; }
struct C2 { char c; long long a : 40; int b : 20; char d; };
char C2_c(const struct C2 *p) { return p->c; }
long long C2_a(const struct C2 *p) { return p->a; }
int C2_b(const struct C2 *p) { return p->b; }
char C2_d(const struct C2 *p) { return p->d; }
struct D2 { char c : 3; int  : 0; char e : 2; short  : 0; int b : 9; char d; };
char D2_c(const struct D2 *p) { return p->c; }
char D2_e(const struct D2 *p) { return p->e; }
int D2_b(const struct D2 *p) { return p->b; }
char D2_d(const struct D2 *p) { return p->d; }
struct E2 { short a : 9; short b : 9; char x : 5; int y : 27; int w : 5; };
short E2_a(const struct E2 *p) { return p->a; }
short E2_b(const struct E2 *p) { return p->b; }
char E2_x(const struct E2 *p) { return p->x; }
int E2_y(const struct E2 *p) { return p->y; }
int E2_w(const struct E2 *p) { return p->w; }
struct F2 { char c; unsigned a : 31; unsigned b : 2; long long l : 33; char d; };
char F2_c(const struct F2 *p) { return p->c; }
unsigned F2_a(const struct F2 *p) { return p->a; }
unsigned F2_b(const struct F2 *p) { return p->b; }
long long F2_l(const struct F2 *p) { return p->l; }
char F2_d(const struct F2 *p) { return p->d; }
struct G2 { int a : 1; long long l; int b : 17; short s; };
int G2_a(const struct G2 *p) { return p->a; }
long long G2_l(const struct G2 *p) { return p->l; }
int G2_b(const struct G2 *p) { return p->b; }
short G2_s(const struct G2 *p) { return p->s; }
struct I2 { char c; short a : 15; short b : 2; char q : 7; char r : 2; int e : 25; int f : 25; };
char I2_c(const struct I2 *p) { return p->c; }
short I2_a(const struct I2 *p) { return p->a; }
short I2_b(const struct I2 *p) { return p->b; }
char I2_q(const struct I2 *p) { return p->q; }
char I2_r(const struct I2 *p) { return p->r; }
int I2_e(const struct I2 *p) { return p->e; }
int I2_f(const struct I2 *p) { return p->f; }
#pragma pack(4)
struct A4 { char c; int a : 3; int b : 30; char d; };
char A4_c(const struct A4 *p) { return p->c; }
void A4_set_c(struct A4 *p, char v) { p->c = v; }
int A4_a(const struct A4 *p) { return p->a; }
void A4_set_a(struct A4 *p, int v) { p->a = v; }
int A4_b(const struct A4 *p) { return p->b; }
void A4_set_b(struct A4 *p, int v) { p->b = v; }
char A4_d(const struct A4 *p) { return p->d; }
void A4_set_d(struct A4 *p, char v) { p->d = v; }
struct B4 { char c; int a : 26; int b : 7; short s : 10; char d; };
char B4_c(const struct B4 *p) { return p->c; }
void B4_set_c(struct B4 *p, char v) { p->c = v; }
int B4_a(const struct B4 *p) { return p->a; }
void B4_set_a(struct B4 *p, int v) { p->a = v; }
int B4_b(const struct B4 *p) { return p->b; }
void B4_set_b(struct B4 *p, int v) { p->b = v; }
short B4_s(const struct B4 *p) { return p->s; }
void B4_set_s(struct B4 *p, short v) { p->s = v; }
char B4_d(const struct B4 *p) { return p->d; }
void B4_set_d(struct B4 *p, char v) { p->d = v; }
struct C4 { char c; long long a : 40; int b : 20; char d; };
char C4_c(const struct C4 *p) { return p->c; }
void C4_set_c(struct C4 *p, char v) { p->c = v; }
long long C4_a(const struct C4 *p) { return p->a; }
void C4_set_a(struct C4 *p, long long v) { p->a = v; }
int C4_b(const struct C4 *p) { return p->b; }
void C4_set_b(struct C4 *p, int v) { p->b = v; }
char C4_d(const struct C4 *p) { return p->d; }
void C4_set_d(struct C4 *p, char v) { p->d = v; }
struct D4 { char c : 3; int  : 0; char e : 2; short  : 0; int b : 9; char d; };
char D4_c(const struct D4 *p) { return p->c; }
void D4_set_c(struct D4 *p, char v) { p->c = v; }
char D4_e(const struct D4 *p) { return p->e; }
void D4_set_e(struct D4 *p, char v) { p->e = v; }
int D4_b(const struct D4 *p) { return p->b; }
void D4_set_b(struct D4 *p, int v) { p->b = v; }
char D4_d(const struct D4 *p) { return p->d; }
void D4_set_d(struct D4 *p, char v) { p->d = v; }
struct E4 { short a : 9; short b : 9; char x : 5; int y : 27; int w : 5; };
short E4_a(const struct E4 *p) { return p->a; }
void E4_set_a(struct E4 *p, short v) { p->a = v; }
short E4_b(const struct E4 *p) { return p->b; }
void E4_set_b(struct E4 *p, short v) { p->b = v; }
char E4_x(const struct E4 *p) { return p->x; }
void E4_set_x(struct E4 *p, char v) { p->x = v; }
int E4_y(const struct E4 *p) { return p->y; }
void E4_set_y(struct E4 *p, int v) { p->y = v; }
int E4_w(const struct E4 *p) { return p->w; }
void E4_set_w(struct E4 *p, int v) { p->w = v; }
struct F4 { char c; unsigned a : 31; unsigned b : 2; long long l : 33; char d; };
char F4_c(const struct F4 *p) { return p->c; }
void F4_set_c(struct F4 *p, char v) { p->c = v; }
unsigned F4_a(const struct F4 *p) { return p->a; }
void F4_set_a(struct F4 *p, unsigned v) { p->a = v; }
unsigned F4_b(const struct F4 *p) { return p->b; }
void F4_set_b(struct F4 *p, unsigned v) { p->b = v; }
long long F4_l(const struct F4 *p) { return p->l; }
void F4_set_l(struct F4 *p, long long v) { p->l = v; }
char F4_d(const struct F4 *p) { return p->d; }
void F4_set_d(struct F4 *p, char v) { p->d = v; }
struct G4 { int a : 1; long long l; int b : 17; short s; };
int G4_a(const struct G4 *p) { return p->a; }
void G4_set_a(struct G4 *p, int v) { p->a = v; }
long long G4_l(const struct G4 *p) { return p->l; }
void G4_set_l(struct G4 *p, long long v) { p->l = v; }
int G4_b(const struct G4 *p) { return p->b; }
void G4_set_b(struct G4 *p, int v) { p->b = v; }
short G4_s(const struct G4 *p) { return p->s; }
void G4_set_s(struct G4 *p, short v) { p->s = v; }
struct I4 { char c; short a : 15; short b : 2; char q : 7; char r : 2; int e : 25; int f : 25; };
char I4_c(const struct I4 *p) { return p->c; }
void I4_set_c(struct I4 *p, char v) { p->c = v; }
short I4_a(const struct I4 *p) { return p->a; }
void I4_set_a(struct I4 *p, short v) { p->a = v; }
short I4_b(const struct I4 *p) { return p->b; }
void I4_set_b(struct I4 *p, short v) { p->b = v; }
char I4_q(const struct I4 *p) { return p->q; }
void I4_set_q(struct I4 *p, char v) { p->q = v; }
char I4_r(const struct I4 *p) { return p->r; }
void I4_set_r(struct I4 *p, char v) { p->r = v; }
int I4_e(const struct I4 *p) { return p->e; }
void I4_set_e(struct I4 *p, int v) { p->e = v; }
int I4_f(const struct I4 *p) { return p->f; }
void I4_set_f(struct I4 *p, int v) { p->f = v; }
#pragma pack(8)
struct A8 { char c; int a : 3; int b : 30; char d; };
char A8_c(const struct A8 *p) { return p->c; }
int A8_a(const struct A8 *p) { return p->a; }
int A8_b(const struct A8 *p) { return p->b; }
char A8_d(const struct A8 *p) { return p->d; }
struct B8 { char c; int a : 26; int b : 7; short s : 10; char d; };
char B8_c(const struct B8 *p) { return p->c; }
int B8_a(const struct B8 *p) { return p->a; }
int B8_b(const struct B8 *p) { return p->b; }
short B8_s(const struct B8 *p) { return p->s; }
char B8_d(const struct B8 *p) { return p->d; }
struct C8 { char c; long long a : 40; int b : 20; char d; };
char C8_c(const struct C8 *p) { return p->c; }
long long C8_a(const struct C8 *p) { return p->a; }
int C8_b(const struct C8 *p) { return p->b; }
char C8_d(const struct C8 *p) { return p->d; }
struct D8 { char c : 3; int  : 0; char e : 2; short  : 0; int b : 9; char d; };
char D8_c(const struct D8 *p) { return p->c; }
char D8_e(const struct D8 *p) { return p->e; }
int D8_b(const struct D8 *p) { return p->b; }
char D8_d(const struct D8 *p) { return p->d; }
struct E8 { short a : 9; short b : 9; char x : 5; int y : 27; int w : 5; };
short E8_a(const struct E8 *p) { return p->a; }
short E8_b(const struct E8 *p) { return p->b; }
char E8_x(const struct E8 *p) { return p->x; }
int E8_y(const struct E8 *p) { return p->y; }
int E8_w(const struct E8 *p) { return p->w; }
struct F8 { char c; unsigned a : 31; unsigned b : 2; long long l : 33; char d; };
char F8_c(const struct F8 *p) { return p->c; }
unsigned F8_a(const struct F8 *p) { return p->a; }
unsigned F8_b(const struct F8 *p) { return p->b; }
long long F8_l(const struct F8 *p) { return p->l; }
char F8_d(const struct F8 *p) { return p->d; }
struct G8 { int a : 1; long long l; int b : 17; short s; };
int G8_a(const struct G8 *p) { return p->a; }
long long G8_l(const struct G8 *p) { return p->l; }
int G8_b(const struct G8 *p) { return p->b; }
short G8_s(const struct G8 *p) { return p->s; }
struct I8 { char c; short a : 15; short b : 2; char q : 7; char r : 2; int e : 25; int f : 25; };
char I8_c(const struct I8 *p) { return p->c; }
short I8_a(const struct I8 *p) { return p->a; }
short I8_b(const struct I8 *p) { return p->b; }
char I8_q(const struct I8 *p) { return p->q; }
char I8_r(const struct I8 *p) { return p->r; }
int I8_e(const struct I8 *p) { return p->e; }
int I8_f(const struct I8 *p) { return p->f; }
#pragma pack()
