/* A recursive function whose binary calls h where the source calls g (bin.c).  The attempt
   that compares the other calls as calls and gives the recursive call the binary's value
   stopped at that path to name g as the callee to follow, and was taken for a proof. */
__attribute__((noipa)) int g(int x)
{
    return x + 1;
}

__attribute__((noipa)) int h(int x)
{
    return x + 2;
}

int f(int x)
{
    if (x == 3) {
        return g(x);
    }
    if (x != 4) {
        return h(x);
    }
    return f(x - 1) + 1;
}
