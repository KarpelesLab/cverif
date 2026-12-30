/* Functions that are not constant time for `key`, each in another way (issue #278: what
 * `--explain` shows of a CT-VIOLATION). */
void ext(unsigned);
unsigned tab[16];
/* a branch on the secret */
unsigned leak(unsigned key, unsigned x)
{
    if (key & 1)
        ext(x);
    return x + 7;
}
/* a callee given the secret, which branches on it */
__attribute__((noinline)) unsigned helper(unsigned k, unsigned x)
{
    if (k > 3)
        ext(x);
    return x;
}
unsigned outer(unsigned key, unsigned x) { return helper(key, x) + x; }
/* a load whose address depends on the secret */
unsigned lookup(unsigned key) { return tab[key & 15]; }
