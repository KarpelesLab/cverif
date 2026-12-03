static struct { int a; short b; char c; int d; } st;
void set(int x) { st.a = x; st.c = 1; }
int get(void) { return st.a + st.d; }
int get2(void) { return st.a + st.d; }
int get3(void) { return st.c; }
