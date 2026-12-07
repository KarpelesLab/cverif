/* Static arrays of which the unit only ever accesses some elements, at constant indices:
   LLVM replaces each by one object per element accessed (`args.0`, `tab.0`, `tab.1`) and
   drops the rest.  Built with -DMUTANT=n, the binary does something else; the source stays
   as below (but for -DWIDE, with which the source reads one more element than the binary):
     1: get() reads args[1] (another element, with another initial value);
     2: pair() reads tab[2] where the source reads tab[5] (another initial value);
     3: get() also reads an element at an index it is given (no part for it). */
static unsigned char args[8] = {7, 9};
static unsigned short tab[6] = {1, 2, 3, 4, 5, 6};

void set(unsigned char a)
{
    args[0] = a;
}

#if MUTANT == 1
unsigned char get(void) { return args[1]; }
#elif MUTANT == 3
unsigned char get(int i) { return args[0] + args[i & 7]; }
#elif defined(WIDE)
unsigned char get(void) { return args[0] + args[1]; }
#else
unsigned char get(void) { return args[0]; }
#endif

void put(unsigned short v)
{
    tab[0] = v;
    tab[5]++;
}

#if MUTANT == 2
int pair(void) { return tab[0] + tab[2]; }
#else
int pair(void) { return tab[0] + tab[5]; }
#endif
