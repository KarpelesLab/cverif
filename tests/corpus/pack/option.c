/* The layout of structures under `-fpack-struct` and `-fpack-struct=N`: each function
   returns the size and alignment of a structure, or the offset of one of its members, as
   the compiler laid it out.  GCC and clang differ under the option (measured, GCC 16.2 and
   clang 22 for ARM): on a zero-width bit-field, on `#pragma pack(0)`, and on what
   `-fpack-struct` alone means. */
#define SZ(t) sizeof(struct t), _Alignof(struct t)
#define O(t, m) __builtin_offsetof(struct t, m)
struct inner { char c; int i; };
struct a { char c; int i; short s; long long ll; double d; };
struct b { char c; int i __attribute__((aligned(4))); };
struct c { char c; int i; } __attribute__((aligned(8)));
struct d { char c; int i; } __attribute__((packed));
struct e { char c; int b1 : 3; int b2 : 30; char c2; int b3 : 5; };
struct f { char c; int : 0; char c2; int b : 4; };
struct g { char c; struct inner in; char c2; struct a a; };
union u { char c; int i; long long ll; };
struct h { char c; long long ll __attribute__((aligned(16))); };
struct i { char c; int x __attribute__((packed)); long long y; };
struct k { char c; union u u; char arr[3]; short s; };
struct l { char c; _Alignas(8) int x; };
struct m { char c; short s : 9; long long ll : 40; char d; };
enum en { E1, E2 };
struct n { char c; enum en e; void *p; };
#pragma pack(2)
struct p2 { char c; int i; long long ll; };
#pragma pack()
struct p0 { char c; int i; long long ll; };
#pragma pack(push, 8)
struct p8 { char c; int i; long long ll; };
#pragma pack(pop)
struct pp { char c; int i; long long ll; };
#pragma pack(push)
#pragma pack(4)
struct p4 { char c; int i; long long ll; struct a a; };
#pragma pack(pop)
struct pq { char c; int i; long long ll; };
#pragma pack(0)
struct pz { char c; int i; long long ll; };
#pragma pack(16)
struct p16 { char c; int i; long long ll; };
#pragma pack()
unsigned b0(void) { return sizeof(struct a) | _Alignof(struct a) << 16; }
unsigned b1(void) { return O(a,i); }
unsigned b2(void) { return O(a,s); }
unsigned b3(void) { return O(a,ll); }
unsigned b4(void) { return O(a,d); }
unsigned b5(void) { return sizeof(struct b) | _Alignof(struct b) << 16; }
unsigned b6(void) { return O(b,i); }
unsigned b7(void) { return sizeof(struct c) | _Alignof(struct c) << 16; }
unsigned b8(void) { return O(c,i); }
unsigned b9(void) { return sizeof(struct d) | _Alignof(struct d) << 16; }
unsigned b10(void) { return O(d,i); }
unsigned b11(void) { return sizeof(struct e) | _Alignof(struct e) << 16; }
unsigned b12(void) { return O(e,c2); }
unsigned b13(void) { return sizeof(struct f) | _Alignof(struct f) << 16; }
unsigned b14(void) { return O(f,c2); }
unsigned b15(void) { return sizeof(struct g) | _Alignof(struct g) << 16; }
unsigned b16(void) { return O(g,in); }
unsigned b17(void) { return O(g,c2); }
unsigned b18(void) { return O(g,a); }
unsigned b19(void) { return sizeof(union u); }
unsigned b20(void) { return _Alignof(union u); }
unsigned b21(void) { return sizeof(struct h) | _Alignof(struct h) << 16; }
unsigned b22(void) { return O(h,ll); }
unsigned b23(void) { return sizeof(struct i) | _Alignof(struct i) << 16; }
unsigned b24(void) { return O(i,x); }
unsigned b25(void) { return O(i,y); }
unsigned b28(void) { return sizeof(struct k) | _Alignof(struct k) << 16; }
unsigned b29(void) { return O(k,u); }
unsigned b30(void) { return O(k,arr); }
unsigned b31(void) { return O(k,s); }
unsigned b32(void) { return sizeof(struct l) | _Alignof(struct l) << 16; }
unsigned b33(void) { return O(l,x); }
unsigned b34(void) { return sizeof(struct m) | _Alignof(struct m) << 16; }
unsigned b35(void) { return O(m,d); }
unsigned b36(void) { return sizeof(struct n) | _Alignof(struct n) << 16; }
unsigned b37(void) { return O(n,e); }
unsigned b38(void) { return O(n,p); }
unsigned b39(void) { return sizeof(struct p2) | _Alignof(struct p2) << 16; }
unsigned b40(void) { return O(p2,i); }
unsigned b41(void) { return O(p2,ll); }
unsigned b42(void) { return sizeof(struct p0) | _Alignof(struct p0) << 16; }
unsigned b43(void) { return O(p0,i); }
unsigned b44(void) { return O(p0,ll); }
unsigned b45(void) { return sizeof(struct p8) | _Alignof(struct p8) << 16; }
unsigned b46(void) { return O(p8,i); }
unsigned b47(void) { return O(p8,ll); }
unsigned b48(void) { return sizeof(struct pp) | _Alignof(struct pp) << 16; }
unsigned b49(void) { return O(pp,i); }
unsigned b50(void) { return O(pp,ll); }
unsigned b51(void) { return sizeof(struct p4) | _Alignof(struct p4) << 16; }
unsigned b52(void) { return O(p4,i); }
unsigned b53(void) { return O(p4,ll); }
unsigned b54(void) { return O(p4,a); }
unsigned b55(void) { return sizeof(struct pq) | _Alignof(struct pq) << 16; }
unsigned b56(void) { return O(pq,i); }
unsigned b57(void) { return O(pq,ll); }
unsigned b58(void) { return sizeof(struct pz) | _Alignof(struct pz) << 16; }
unsigned b59(void) { return O(pz,i); }
unsigned b60(void) { return O(pz,ll); }
unsigned b61(void) { return sizeof(struct p16) | _Alignof(struct p16) << 16; }
unsigned b62(void) { return O(p16,i); }
unsigned b63(void) { return O(p16,ll); }
unsigned b64(void) { return sizeof(enum en); }
struct z1 { char c; int : 0; char c2; };
struct z2 { char c; long long : 0; char c2; };
struct z3 { char c; short : 0; char c2; int i; };
struct z4 { char c; char : 0; char c2; long long l; };
#pragma pack(1)
struct y1 { char c; int : 0; char c2; };
struct y2 { char c; long long : 0; char c2; };
#pragma pack(2)
struct x1 { char c; int : 0; char c2; };
struct x2 { char c; long long : 0; char c2; int i; };
#pragma pack(4)
struct w1 { char c; int : 0; char c2; };
struct w2 { char c; long long : 0; char c2; long long l; };
#pragma pack(8)
struct v1 { char c; int : 0; char c2; };
struct v2 { char c; long long : 0; char c2; long long l; };
#pragma pack(push, 0)
struct q1 { char c; int i; long long ll; };
struct q2 { char c; int : 0; char c2; };
#pragma pack(pop)
#pragma pack()
#pragma pack(push)
#pragma pack(0)
struct r1 { char c; int i; long long ll; };
#pragma pack(pop)
struct r2 { char c; int i; long long ll; };
struct t1 { char c; int : 0; char c2; } __attribute__((packed));
struct t2 { char c; int i; int : 0; char c2; } __attribute__((aligned(8)));
enum en2 { A, B };
struct s1 { char c; enum en2 e; long long ll; };
unsigned z0(void) { return sizeof(struct z1) | _Alignof(struct z1) << 16; }
unsigned z1(void) { return O(z1,c2); }
unsigned z2(void) { return sizeof(struct z2) | _Alignof(struct z2) << 16; }
unsigned z3(void) { return O(z2,c2); }
unsigned z4(void) { return sizeof(struct z3) | _Alignof(struct z3) << 16; }
unsigned z5(void) { return O(z3,c2); }
unsigned z6(void) { return O(z3,i); }
unsigned z7(void) { return sizeof(struct z4) | _Alignof(struct z4) << 16; }
unsigned z8(void) { return O(z4,c2); }
unsigned z9(void) { return O(z4,l); }
unsigned z10(void) { return sizeof(struct y1) | _Alignof(struct y1) << 16; }
unsigned z11(void) { return O(y1,c2); }
unsigned z12(void) { return sizeof(struct y2) | _Alignof(struct y2) << 16; }
unsigned z13(void) { return O(y2,c2); }
unsigned z14(void) { return sizeof(struct x1) | _Alignof(struct x1) << 16; }
unsigned z15(void) { return O(x1,c2); }
unsigned z16(void) { return sizeof(struct x2) | _Alignof(struct x2) << 16; }
unsigned z17(void) { return O(x2,c2); }
unsigned z18(void) { return O(x2,i); }
unsigned z19(void) { return sizeof(struct w1) | _Alignof(struct w1) << 16; }
unsigned z20(void) { return O(w1,c2); }
unsigned z21(void) { return sizeof(struct w2) | _Alignof(struct w2) << 16; }
unsigned z22(void) { return O(w2,c2); }
unsigned z23(void) { return O(w2,l); }
unsigned z24(void) { return sizeof(struct v1) | _Alignof(struct v1) << 16; }
unsigned z25(void) { return O(v1,c2); }
unsigned z26(void) { return sizeof(struct v2) | _Alignof(struct v2) << 16; }
unsigned z27(void) { return O(v2,c2); }
unsigned z28(void) { return O(v2,l); }
unsigned z29(void) { return sizeof(struct q1) | _Alignof(struct q1) << 16; }
unsigned z30(void) { return O(q1,i); }
unsigned z31(void) { return O(q1,ll); }
unsigned z32(void) { return sizeof(struct q2) | _Alignof(struct q2) << 16; }
unsigned z33(void) { return O(q2,c2); }
unsigned z34(void) { return sizeof(struct r1) | _Alignof(struct r1) << 16; }
unsigned z35(void) { return O(r1,i); }
unsigned z36(void) { return O(r1,ll); }
unsigned z37(void) { return sizeof(struct r2) | _Alignof(struct r2) << 16; }
unsigned z38(void) { return O(r2,i); }
unsigned z39(void) { return O(r2,ll); }
unsigned z40(void) { return sizeof(struct t1) | _Alignof(struct t1) << 16; }
unsigned z41(void) { return O(t1,c2); }
unsigned z42(void) { return sizeof(struct t2) | _Alignof(struct t2) << 16; }
unsigned z43(void) { return O(t2,c2); }
unsigned z44(void) { return sizeof(struct s1) | _Alignof(struct s1) << 16; }
unsigned z45(void) { return O(s1,e); }
unsigned z46(void) { return O(s1,ll); }
