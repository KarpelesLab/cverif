/* A static structure whose address is never used as a whole: LLVM replaces it by one
   object per member (`st.0`, `st.1`), both zero at first, and every function uses both, so
   nothing in the image's bytes tells which object is which member.  The placement is then a
   choice (by the numbers in the names, a suggestion only): proofs stand under any placement,
   and a difference is not reported as one.  With -DMUTANT, diff() subtracts the other way. */
static struct {
    int a;
    int b;
} st;

void swap(void)
{
    int t = st.a;
    st.a = st.b;
    st.b = t;
}

#ifdef MUTANT
int diff(void) { return st.b - st.a; }
#else
int diff(void) { return st.a - st.b; }
#endif
