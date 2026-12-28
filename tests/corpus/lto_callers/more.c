/* More uses of `copy` (see lib.c), in a unit of its own that is given as a source and is
   not part of the image: what the sources say of the calls of `copy` is said of all of them.

   ANY: a call with a destination and a length that are the caller's own parameters;
   SMALLER: a call with another length, for which the binary's function is right too;
   EMPTY: a call with length zero, which the binary's function does not test for;
   NULL_DST, MAYBE_NULL: a call with a null destination, and one with a destination that is
   the caller's parameter, which the binary's function does not test for either;
   TABLE: the address of `copy` in a table;
   CAST: a call through another type;
   OTHER_TYPE: a call through a declaration that does not agree with the definition;
   ASM: assembly that names it;
   INLINE: an inline definition of it for this unit, which a call here may use or not;
   WEAK_NAME: another name for it, by a pragma, and a call of that name;
   THROUGH, THROUGH_EMPTY: a call that passes on what a static function is given by its one
   caller: a length the binary's function is right for, and zero. */
typedef __SIZE_TYPE__ size_t;
#if defined OTHER_TYPE
int copy(char *dst, unsigned char dst_len, const char *src, size_t src_len);
#elif defined INLINE
inline int copy(char *dst, size_t dst_len, const char *src, size_t src_len)
{
    return dst && src ? (int)(dst_len + src_len) : -1;
}
#else
int copy(char *dst, size_t dst_len, const char *src, size_t src_len);
#endif
extern char a[16];

#ifdef ANY
int more(char *d, size_t len, const char *s) { return copy(d, len, s, 1); }
#endif
#ifdef SMALLER
int more(const char *s) { return copy(a, 8, s, 1); }
#endif
#ifdef EMPTY
int more(const char *s) { return copy(a, 0, s, 1); }
#endif
#ifdef NULL_DST
int more(const char *s) { return copy(0, 16, s, 1); }
#endif
#ifdef MAYBE_NULL
int more(char *d, const char *s) { return copy(d, 16, s, 1); }
#endif
#ifdef TABLE
int (*const table[])(char *, size_t, const char *, size_t) = { copy };
#endif
#ifdef CAST
int more(const char *s) { return ((int (*)(char *, int, const char *, int))copy)(a, 16, s, 1); }
#endif
#ifdef OTHER_TYPE
int more(const char *s) { return copy(a, 16, s, 1); }
#endif
#ifdef ASM
void more(void) { __asm__("bl copy"); }
#endif
#ifdef INLINE
int more(const char *s) { return copy(a, 0, s, 1); }
#endif
#ifdef WEAK_NAME
#pragma weak copy_too = copy
int copy_too(char *dst, size_t dst_len, const char *src, size_t src_len);
int more(const char *s) { return copy_too(a, 0, s, 1); }
#endif
#if defined THROUGH || defined THROUGH_EMPTY
static int through(size_t len, const char *s) { return copy(a, len, s, 1); }
#ifdef THROUGH
int more(const char *s) { return through(8, s); }
#else
int more(const char *s) { return through(0, s); }
#endif
#endif
