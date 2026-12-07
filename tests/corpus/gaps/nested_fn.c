/* GNU C nested functions whose address is never taken (issue #101): each call runs the
 * body in place, on the enclosing function's objects.  `MUTANT` builds wrong binaries. */
#ifndef MUTANT
#define MUTANT 0
#endif

int copy_bounded(char *buffer, unsigned len, const char *s)
{
	char *p = buffer;
	int put(char ch)
	{
#if MUTANT == 1
		/* Writes one byte past the bound. */
		if ((unsigned)((p - buffer) + 1) > len)
#else
		if ((unsigned)((p - buffer) + 1) >= len)
#endif
			return 0;
		*(p++) = ch;
		return 1;
	}
	while (*s)
		if (!put(*s++))
			break;
	*p = 0;
	return p - buffer;
}

/* A nested function calling another one, and updating the enclosing function's local. */
int sum_sq(int a, int b, int c)
{
	int acc = 0;
	int sq(int x) { return x * x; }
	void add(int x)
	{
#if MUTANT == 2
		acc += sq(x) + 1;
#else
		acc += sq(x);
#endif
	}
	add(a);
	add(b);
	add(c);
	return acc;
}

/* A call in an argument of a call of the same function. */
int twice(int x)
{
	int k = 3;
	int f(int a, int b) { return a * k + b; }
#if MUTANT == 3
	return f(2, f(x, 1));
#else
	return f(1, f(x, 2));
#endif
}

/* Labels inside, and two calls. */
int scan2(const int *v, int n)
{
	int found = -1;
	int scan(int key)
	{
		for (int i = 0; i < n; i++)
			if (v[i] == key)
				goto hit;
		return 0;
	hit:
#if MUTANT == 4
		found = key + 1;
#else
		found = key;
#endif
		return 1;
	}
	return scan(5) + scan(7) + found;
}

/* As OneKey's EXEC_RETRY: a nested function without a prototype called in a retry loop. */
int op(void);
int retry(int tries)
{
	int r;
	int loop_exec() { return op(); }
	do {
		r = loop_exec();
	} while (r != 0 && --tries > 0);
	return r;
}
