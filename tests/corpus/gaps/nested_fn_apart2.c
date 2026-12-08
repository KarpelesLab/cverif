/* GNU C nested functions kept out of line by GCC (issue #125), one calling the other.
 * `MUTANT` builds a wrong binary. */
#ifndef MUTANT
#define MUTANT 0
#endif

/* Two nested functions kept apart, one calling the other (`_puts.0.isra.0` calls `_putc.1`,
 * passing the static chain on), as in a small printf. */
int fill2(char *buffer, unsigned int buffer_len, const char *fmt, const char *arg)
{
	char *pbuffer = buffer;
	char ch;
	__attribute__((noinline)) int _putc(char c)
	{
		if ((unsigned int)((pbuffer - buffer) + 1) >= buffer_len)
			return 0;
		*(pbuffer++) = c;
		*(pbuffer) = '\0';
		return 1;
	}
	__attribute__((noinline)) int _puts(const char *s)
	{
		int n = 0;
		while (*s) {
#if MUTANT == 5
			/* Writes the next character instead. */
			if (!_putc(*s++ + 1))
#else
			if (!_putc(*s++))
#endif
				return n;
			n++;
		}
		return n;
	}
	while ((ch = *(fmt++))) {
		if (ch == '%')
			_puts(arg);
		else
			_putc(ch);
	}
	return pbuffer - buffer;
}
