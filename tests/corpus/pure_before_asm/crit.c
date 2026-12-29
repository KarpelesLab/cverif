/* A string's length tested before a critical section: the compiler tests the first
   character and makes no call of `strlen`, and what the function does next is no call
   either but assembly statements.  Built plain, the binary does what this source says.
   Each macro makes a binary that does not, in the functions that name it:
     NO_SECTION     the statement is not executed
     OTHER_BYTE     another character than the first is tested
     SECTION_FIRST  the statement comes before what the source does first
     WRONG_VALUE    the length is taken for what the test of the first character gives
     NO_CALL        a call of a function that is not the library's is left out
   and OWN_BARRIER one that differs by a barrier only, which one thread does not see. */
#include <string.h>

extern volatile unsigned pending;
extern unsigned other(const char *);

static inline unsigned enter(void)
{
    unsigned mask;
    __asm__ volatile("mrs %0, primask" : "=r"(mask));
    __asm__ volatile("cpsid i");
    return mask;
}

static inline void leave(unsigned mask)
{
    __asm__ volatile("msr primask, %0" : : "r"(mask));
}

/* 0 for no name or an empty one; else one more than what is pending, read with the
   interrupts off. */
unsigned taken(const char *name)
{
#if defined(NO_SECTION)
    if (name == 0 || !strlen(name)) {
        return 0;
    }
    return pending + 1;
#elif defined(OTHER_BYTE)
    if (name == 0 || name[1] == 0) {
        return 0;
    }
    unsigned mask = enter();
    unsigned now = pending;
    leave(mask);
    return now + 1;
#elif defined(SECTION_FIRST)
    unsigned mask = enter();
    if (name == 0 || !strlen(name)) {
        leave(mask);
        return 0;
    }
    unsigned now = pending;
    leave(mask);
    return now + 1;
#else
    if (name == 0 || !strlen(name)) {
        return 0;
    }
    unsigned mask = enter();
    unsigned now = pending;
    leave(mask);
    return now + 1;
#endif
}

/* The critical section in a function of its own, as where a volume is mounted before
   anything is done with the name: followed, its first event is the statement. */
static __attribute__((noinline)) unsigned held(void)
{
    unsigned mask = enter();
    unsigned now = pending;
    leave(mask);
    return now;
}

unsigned erased(const char *name)
{
#if defined(NO_SECTION)
    if (name == 0 || !strlen(name)) {
        return 0;
    }
    return pending + 1;
#elif defined(OTHER_BYTE)
    if (name == 0 || name[1] == 0) {
        return 0;
    }
    return held() + 1;
#elif defined(SECTION_FIRST)
    unsigned now = held();
    if (name == 0 || !strlen(name)) {
        return 0;
    }
    return now + 1;
#else
    if (name == 0 || !strlen(name)) {
        return 0;
    }
    return held() + 1;
#endif
}

/* The same before a barrier, which is matched with the source's or passed over. */
unsigned synced(const char *name)
{
#if defined(NO_SECTION)
    return name != 0 && strlen(name) != 0;
#else
    if (name == 0 || !strlen(name)) {
        return 0;
    }
    __asm__ volatile("dmb");
    return 1;
#endif
}

/* The same before an atomic store, which the compiler makes between two barriers. */
extern unsigned raised_flag;

unsigned raised(const char *name)
{
    if (name == 0 || !strlen(name)) {
        return 0;
    }
#if defined(NO_SECTION)
    raised_flag = 1;
#else
    __atomic_store_n(&raised_flag, 1, __ATOMIC_SEQ_CST);
#endif
    return 1;
}

/* Two lengths the binary does not compute, then a supervisor call. */
unsigned both(const char *a, const char *b)
{
#if defined(OTHER_BYTE)
    if (!strlen(a) || b[1] == 0) {
        return 0;
    }
#else
    if (!strlen(a) || !strlen(b)) {
        return 0;
    }
#endif
    __asm__ volatile("svc 7");
    return 1;
}

/* What the statement writes is whether the length is zero, which the first character
   says. */
unsigned masked(const char *name)
{
#if defined(WRONG_VALUE)
    unsigned level = name[1] != 0;
#else
    unsigned level = strlen(name) != 0;
#endif
    __asm__ volatile("msr basepri, %0" : : "r"(level));
    return 0;
}

/* The length itself, returned after the statement: the first character does not say
   it. */
unsigned measured(const char *name)
{
#if defined(WRONG_VALUE)
    __asm__ volatile("cpsid i");
    return name[0] != 0;
#else
    unsigned n = strlen(name);
    __asm__ volatile("cpsid i");
    return n;
#endif
}

/* What is pending is read before the interrupts are turned off, not after. */
unsigned sampled(const char *name)
{
    if (!strlen(name)) {
        return 0;
    }
#if defined(SECTION_FIRST)
    __asm__ volatile("cpsid i");
    unsigned now = pending;
#else
    unsigned now = pending;
    __asm__ volatile("cpsid i");
#endif
    return now + 1;
}

/* A call of a function that is not one of the library's pure ones is never left out. */
unsigned logged(const char *name)
{
#if !defined(NO_CALL)
    other(name);
#endif
    __asm__ volatile("cpsid i");
    return 0;
}

/* A barrier of the binary's own, before a call it does make. */
unsigned counted(const char *name)
{
#if defined(OWN_BARRIER)
    __asm__ volatile("dmb");
#endif
    unsigned n = strlen(name) + 3;
    __asm__ volatile("dmb");
    return n;
}
