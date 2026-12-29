/* The type of a string literal with a prefix.  With WRONG, what `str32` returns where a
   `U` string is an array of `unsigned int`, as cverif used to read it for GCC too. */
#ifdef WRONG
int str32(void) { return 1; }
#else
int str32(void) { return _Generic(U"a", unsigned *: 1, unsigned long *: 2, default: 3); }
#endif

/* The same before and after: `char16_t` is `unsigned short`, `wchar_t` has four bytes
   (two under -fshort-wchar), a `u8` string has the bytes of a plain one. */
int str16(void) { return _Generic(u"a", unsigned short *: 1, default: 3) * 10 + sizeof(u"ab"); }
int wide_size(void) { return sizeof(L"ab"); }
int utf8_size(void) { return sizeof(u8"ab") + (u8"\xff"[0] > 0); }

/* An array of `char` before C23 and of `unsigned char` from C23 on. */
int utf8(void) { return _Generic(u8"a", char *: 1, unsigned char *: 2, default: 3); }

int main(void) { return 0; }
