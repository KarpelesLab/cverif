/* GNU C nested functions that are not modelled (issue #101). */
int apply(int (*f)(int), int x);

/* Its address is taken: GCC builds a trampoline on the stack. */
int by_pointer(int n)
{
	int f(int k) { return k + n; }
	return apply(f, 3);
}

/* It calls itself. */
int recursive(int n)
{
	int f(int k) { return k ? 1 + f(k - 1) : 0; }
	return f(n & 7);
}
