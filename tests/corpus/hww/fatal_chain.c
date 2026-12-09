/* Issue #128: Trezor's `ensure`, whose failure calls `__fatal_error(msg, __FILE_NAME__,
   __LINE__)` under a header's fallback for a compiler without `__FILE_NAME__`.  Whether the
   compiler predefines it is not_sure: in the reading where it does not, the source passes
   `__FILE__`, the name the build gave the file, where the binary passes the base name.  The
   error handler and what it calls have code in the image. */
#ifndef __FILE_NAME__
#define __FILE_NAME__ __FILE__
#endif
/* The binary of RET=2 returns another value. */
#ifndef RET
#define RET 1
#endif

char last_file[16];
int last_line;
const char *last_msg;

__attribute__((noinline)) void show(const char *msg, const char *file, int line)
{
    last_msg = msg;
    for (int i = 0; i < 15 && file[i]; i++)
        last_file[i] = file[i];
    last_line = line;
}

__attribute__((noreturn, noinline)) void fatal(const char *msg, const char *file, int line)
{
    show(msg, file, line);
    for (;;)
        ;
}

#define ensure(c, msg) ((c) ? (void)0 : fatal(msg, __FILE_NAME__, __LINE__))

/* MUTANT_FILE: the binary is built as if from a file of another name (same line). */
#ifdef MUTANT_FILE
#line 38 "other.c"
#endif
int checked(int x)
{
    ensure(x < 10, "too big");
    return x + RET;
}

/* An error halt that keeps its code in a static the image may not name (linked with -x). */
#ifndef CODE
#define CODE 7
#endif
static volatile int seen;

__attribute__((noreturn, noinline)) void halt(int code)
{
    seen = code;
    for (;;)
        ;
}

int guard(int x)
{
    if (x > 100)
        halt(CODE);
    return x;
}

void _start(void) {}
