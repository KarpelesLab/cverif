typedef unsigned int size_t;
typedef __builtin_va_list va_list;
#define bos(p) __builtin_object_size(p, 0)
void use(char *);
int snprintf(char *, size_t, const char *, ...);
int sprintf(char *, const char *, ...);
int vsnprintf(char *, size_t, const char *, va_list);
/* The flag of the fortified printf functions (the third argument of __snprintf_chk, the
 * second of __sprintf_chk) selects what they check: it is part of the call. */
void f1(unsigned v) { char b[8]; __builtin___snprintf_chk(b, sizeof b, 1, bos(b), "%u", v); use(b); }
void f2(unsigned v) { char b[16]; __builtin___sprintf_chk(b, 1, bos(b), "%u", v); use(b); }
void f3(const char *f, va_list ap) { char b[8]; __builtin___vsnprintf_chk(b, sizeof b, 1, bos(b), f, ap); use(b); }
void g1(unsigned v) { char b[8]; __builtin___snprintf_chk(b, sizeof b, 1, bos(b), "%u", v); use(b); }
void g2(unsigned v) { char b[16]; __builtin___sprintf_chk(b, 1, bos(b), "%u", v); use(b); }
void g3(const char *f, va_list ap) { char b[8]; __builtin___vsnprintf_chk(b, sizeof b, 1, bos(b), f, ap); use(b); }
