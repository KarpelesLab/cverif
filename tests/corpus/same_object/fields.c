/* C11 6.5.6p8, issue #279. The second read can be folded if t would
   have to start outside the array, including when the actual access
   bypasses the scalar load/store paths. With FOLD, do it in every case. */

struct bits { unsigned pad : 4; unsigned middle : 13; unsigned high : 15; };
struct pair { unsigned left; unsigned right; };
struct bits flags[4], *bits;
struct pair pairs[4], *rows;

#ifdef FOLD
#define AGAIN(e) before
#else
#define AGAIN(e) (e)
#endif

#define FIELD_READ(name, K, field)                      \
    int name(unsigned x)                                \
    {                                                   \
        struct bits *t = bits;                          \
        unsigned before = t[K].field;                   \
        flags[1].field = x;                             \
        return before == AGAIN(t[K].field);             \
    }
FIELD_READ(read_far, 116, middle)
FIELD_READ(read_before, 2, high)    /* t would be one element before flags */
FIELD_READ(read_first, 1, high)     /* t may be flags */
FIELD_READ(read_past, -3, high)     /* t may be flags + 4 */
FIELD_READ(read_beyond, -4, high)   /* t would be flags + 5 */

#define FIELD_WRITE(name, K, op)                        \
    int name(unsigned x)                                \
    {                                                   \
        struct bits *t = bits;                          \
        unsigned before = flags[1].middle;              \
        t[K].middle op x;                               \
        return before == AGAIN(flags[1].middle);        \
    }
FIELD_WRITE(write_far, 116, =)
FIELD_WRITE(write_first, 1, =)
FIELD_WRITE(add_before, 2, +=)
FIELD_WRITE(add_first, 1, +=)

#define COPY_TO(name, K)                                \
    int name(struct pair x)                             \
    {                                                   \
        struct pair *t = rows;                          \
        unsigned before = pairs[1].right;               \
        t[K] = x;                                       \
        return before == AGAIN(pairs[1].right);         \
    }
COPY_TO(copy_far, 116)
COPY_TO(copy_first, 1)
COPY_TO(copy_past, -3)
COPY_TO(copy_beyond, -4)

#define COPY_FROM(name, K)                              \
    int name(unsigned x)                                \
    {                                                   \
        struct pair *t = rows, one, two;                \
        one = t[K];                                     \
        pairs[1].right = x;                             \
        two = t[K];                                     \
        unsigned before = one.right;                    \
        return before == AGAIN(two.right);              \
    }
COPY_FROM(from_before, 2)
COPY_FROM(from_first, 1)
