/* Internal functions whose callers only pass the address of an object or of a member of one
   (`&msg->member`, an array member that decays): the address is not null (a null pointer
   points to no object, C11 6.3.2.3p3, and `p->m` with `p` null is undefined, 6.5.2.3p4), and
   gcc drops the callee's `!value` test (KeepKey's cosmos_validate_unsigned_decimal, issue
   #79).  The functions are verified for those values only. */
#include <stdbool.h>

typedef struct {
    int has_sender;
    char sender[20];
    char height[16];
    char number[16];
} Msg;

int report(int);

static __attribute__((noinline)) bool decimal(const char *value) {
#if MUTANT == 1
    /* Differs at null alone: no caller passes it. */
    if (!value) {
        return true;
    }
    if (value[0] == '\0') {
        return false;
    }
#elif MUTANT == 2
    /* Differs for a value every caller may pass. */
    if (!value || value[0] == '\0') {
        return true;
    }
#else
    if (!value || value[0] == '\0') {
        return false;
    }
#endif
    for (const char *p = value; *p; ++p) {
        if (*p < '0' || *p > '9') {
            return false;
        }
    }
    if (value[0] == '0' && value[1] != '\0') {
        return false;
    }
    return true;
}

static const char limit[] = "4096";

/* Array members that decay, an element at a constant index, an array object. */
int check_msg(const Msg *msg) {
    if (!msg->has_sender || !decimal(msg->height) || !decimal(msg->number) || !decimal(&msg->sender[2])) {
        return 0;
    }
    return decimal(limit);
}

/* The address of a member at offset 0 is `msg` itself, not counted as nonzero (code passes
   `&p->first` for a null `p` often enough, and compilers keep the test): verified for every
   argument, although the other call passes a local's address. */
static __attribute__((noinline)) int first(const int *v) {
#if MUTANT == 3
    if (!v) {
        return 5;
    }
#else
    if (!v) {
        return 4;
    }
#endif
    return *v + 1;
}

int use_first(const Msg *msg) {
    int k = 3;
    return first(&msg->has_sender) + first(&k);
}

/* One caller passes a pointer that may be null: nothing is known of `maybe`'s parameter. */
static __attribute__((noinline)) int maybe(const int *v) {
#if MUTANT == 4
    if (!v) {
        return 9;
    }
#else
    if (!v) {
        return 8;
    }
#endif
    return *v;
}

int use_maybe(const Msg *msg, const int *q) {
    return maybe(&msg->has_sender) + maybe(q);
}

/* Its address is taken: verified for every argument. */
static __attribute__((noinline)) int taken(const int *v) {
#if MUTANT == 5
    if (!v) {
        return 7;
    }
#else
    if (!v) {
        return 6;
    }
#endif
    return *v;
}

int (*const taken_ptr)(const int *) = taken;

int use_taken(const Msg *msg) {
    return taken(&msg->has_sender);
}
