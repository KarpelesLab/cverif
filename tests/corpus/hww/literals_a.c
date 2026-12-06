/* A string literal whose first bytes, up to an embedded null, are those of another (an
   ABI encoding that starts with a function selector).  Built with -DMUTANT=1, the binary
   passes the shorter literal where the source passes this one. */
void take(const char *);
void _start(void) {}
void approve_all(void) {
#if MUTANT == 1
  take("\x09\x5e\xa7\xb3");
#else
  take("\x09\x5e\xa7\xb3\x00\x00\x00\x00\x7a\x25");
#endif
}
void approve_some(void) { take("\x09\x5e\xa7\xb3\x00\x00\x00\x00\x7a\x25"); }
