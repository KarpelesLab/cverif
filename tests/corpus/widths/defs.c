typedef unsigned char u8;
u8 gb;
u8 g_as_int = 3;
u8 pad_after[3];
int sg;
u8 get(void) { return gb; }
u8 inc(u8 x) { return x + 1; }
signed char sget(void) { return gb; }
_Bool bget(void) { return gb & 1; }
int wide(void) { return gb * 1000; }
short hget(void) { return gb << 8; }
