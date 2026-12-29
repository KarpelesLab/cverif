/* The type of the value of a bit-field.  With WRONG, what each function does where a
   bit-field has the type it is declared with and an assignment to it is not promoted, as
   cverif used to read it. */
struct B {
    unsigned f : 3;
    unsigned long long a : 20;
    unsigned full : 32;
    unsigned long long h : 40;
    unsigned b8 : 8;
};

#ifdef WRONG
int generic(struct B *s) { (void)s; return 3; }
int assigned(struct B *s) { s->f = 7; return 0; }
int before(struct B *s) { ++s->f; return 0; }
int wide(struct B *s) { (void)s; return 0; }
int size(struct B *s) { (void)s; return 8; }
int divided(struct B *s) { s->f = 0; return 0; }
int byte(struct B *s) { (void)s; return 1; }
int asg_size(struct B *s) { (void)s; return 4; }
int stmt_value(struct B *s) { (void)s; return 0; }
#else
int generic(struct B *s) { return _Generic(s->f, unsigned: 1, int: 3, default: 2); }
int assigned(struct B *s) { return (s->f = 7) - 8 < 0; }
int before(struct B *s) { return (++s->f) - 8 < 0; }
int wide(struct B *s) { return s->a - 1 < 0; }
int size(struct B *s) { return sizeof(+s->a); }
int divided(struct B *s) { s->f /= -1; return s->f; }
int byte(struct B *s) { return _Generic(s->b8, unsigned: 1, unsigned char: 3, default: 2); }
int asg_size(struct B *s) { return sizeof(s->f = 1); }
int stmt_value(struct B *s) { return ({ s->f; }) - 8 < 0; }
#endif

/* A bit-field of the full width of its type has that type; one of 40 bits is stored and
   read back as the type it is declared with. */
int full(struct B *s) { return _Generic(s->full, unsigned: 1, int: 3, default: 2); }
unsigned long long kept(struct B *s, unsigned long long v) { s->h = v; return s->h; }

/* The compiler's own: the value before an increment is an `int` to GCC and has the declared
   type to clang, as the value of a statement expression that ends in a bit-field (above);
   GCC computes with a bit-field of 40 bits in 40 bits. */
int after(struct B *s) { return (s->f++) - 8 < 0; }
int shifted(struct B *s) { return (s->h << 30) != 0; }

int main(void) { return 0; }
