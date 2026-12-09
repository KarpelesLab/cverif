/* Undefined behaviour after a point where the program may stop (see tests/ub_order.rs): a
 * call to a function that may not return, or a volatile access.  The source's behaviour up
 * to that point is defined whatever comes after it. */

extern void stop(void);
extern void note(int);
int arr[4];

/* An int access after a call: aligned only once the call has returned. */
int after_call(int *p) {
    stop();
    return *p;
}

/* An element after a call: the index is in bounds only once the call has returned. */
void index_after_call(int i) {
    note(i);
    arr[i] = 1;
}

/* A store through an int pointer after a volatile write. */
void store_after_volatile(volatile int *r, int *p, int v) {
    *r = 1;
    *p = v;
}

/* A volatile write, then an element. */
void volatile_then_index(volatile int *r, int i) {
    *r = 1;
    arr[i] = 2;
}

/* Undefined behaviour that is certain, after a call. */
void stop_then_unreachable(void) {
    stop();
    __builtin_unreachable();
}

/* Undefined behaviour that is certain, after a volatile read. */
int read_then_past_end(volatile int *r) {
    int x = *r;
    return x + arr[4];
}

int g;

/* A signed addition after a call: it does not overflow only once the call has returned. */
void overflow_after_call(int x) {
    note(x);
    g = x + 1;
}

/* A store through a pointer after a call: not null only once the call has returned. */
void deref_after_call(int *p) {
    note(0);
    *p = 1;
}

/* A store through an int pointer after a loop of calls. */
void notes_then_store(int n, int *p) {
    for (int i = 0; i < n; i++)
        note(i);
    *p = 0;
}
