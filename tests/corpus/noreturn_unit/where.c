/* Where `noreturn` is written says which function does not return: the one whose
   declarator it stands before or after, or every one of a declaration whose specifiers
   have it.  Not the next declarator of the list, and not the function a parameter, a
   member or another object of the declaration points to. */
void stop(unsigned) __attribute__((noreturn)), note(unsigned);
void run(void (*cb)(void) __attribute__((noreturn)), unsigned);
extern void (*hook)(void) __attribute__((noreturn)), emit(unsigned);
struct ops {
    void (*fatal)(void) __attribute__((noreturn));
} *ops_of(unsigned);
void first(unsigned), __attribute__((noreturn)) second(unsigned), third(unsigned);
__attribute__((noreturn)) void both_a(unsigned), both_b(unsigned);

#define AFTER(name, call)                                                                          \
    unsigned name(unsigned x)                                                                      \
    {                                                                                              \
        if (x > 9) {                                                                               \
            call;                                                                                  \
            return 7;                                                                              \
        }                                                                                          \
        return x + 1;                                                                              \
    }

AFTER(after_note, note(x))
AFTER(after_run, run(0, x))
AFTER(after_emit, emit(x))
AFTER(after_ops, ops_of(x))
AFTER(after_first, first(x))
AFTER(after_third, third(x))
AFTER(after_stop, stop(x))
AFTER(after_second, second(x))
AFTER(after_both_a, both_a(x))
AFTER(after_both_b, both_b(x))
