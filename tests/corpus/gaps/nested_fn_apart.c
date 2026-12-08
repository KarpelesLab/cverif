/* GNU C nested functions that GCC keeps out of line (issue #125): `put.0.isra.0`, called
 * with the enclosing function's frame in the static chain register (r12), through which it
 * reads and writes the enclosing function's objects.  `MUTANT` builds wrong binaries. */
#ifndef MUTANT
#define MUTANT 0
#endif
/* `APART` keeps `put` of `fill` out of line at every level (the source verified is the same
 * without it: an attribute that changes no value).  The mutant that ignores the bound keeps it
 * out of line too: GCC would inline it, being smaller. */
#if defined(APART) || MUTANT == 3
#define KEEP __attribute__((noinline))
#else
#define KEEP
#endif

/* The case of the issue: called at two places, GCC keeps it apart at -Os. */
int fill(char *buffer, unsigned int buffer_len, const char *fmt)
{
	char *pbuffer = buffer;
	char ch;
	KEEP int put(char c)
	{
#if MUTANT == 3
		/* Ignores the bound. */
		(void)buffer_len;
#else
		if ((unsigned int)((pbuffer - buffer) + 1) >= buffer_len)
			return 0;
#endif
#if MUTANT == 1
		/* Moves the wrong object of the enclosing frame. */
		*(buffer++) = c;
		*(buffer) = '\0';
#elif MUTANT == 2
		*(pbuffer++) = c;
		*(pbuffer) = '\0';
		pbuffer++;
#else
		*(pbuffer++) = c;
		*(pbuffer) = '\0';
#endif
		return 1;
	}
	while ((ch = *(fmt++))) {
		if (ch == '%')
			put('%');
		put(ch);
	}
	return pbuffer - buffer;
}

/* Kept apart at every level, and its result used. */
int fill_nl(char *buffer, unsigned int buffer_len, const char *s)
{
	char *pbuffer = buffer;
	__attribute__((noinline)) int put(char c)
	{
#if MUTANT == 4
		if ((unsigned int)((pbuffer - buffer) + 1) > buffer_len)
#else
		if ((unsigned int)((pbuffer - buffer) + 1) >= buffer_len)
#endif
			return 0;
		*(pbuffer++) = c;
		*(pbuffer) = '\0';
		return 1;
	}
	while (*s)
		if (!put(*s++))
			break;
	return pbuffer - buffer;
}
