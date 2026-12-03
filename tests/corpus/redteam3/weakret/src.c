/* A callee whose source returns its parameter, but whose definition the linker may replace
   (weak) or that is not in the image at all: the caller's binary drops the result. */
__attribute__((weak)) int idw(int x) { return x; }
int h8w(int x) { return idw(x); }
int ida(int x) { return x; }
int h8a(int x) { return ida(x); }
int idk(int x) { return x; }
int ok(int x) { return idk(x); }
