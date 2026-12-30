/* The deferred-expansion idiom of micro-ecc (#276): `DEFER` keeps the name of a
   function-like macro away from its parentheses for one scan, and each `EVAL2` scans once
   more.  `sum` repeats a part of an expression; `vli_add` repeats the text of an `asm`
   statement, as the unrolled loops of micro-ecc's asm_arm.inc do. */
#define CONCATX(a, ...) a ## __VA_ARGS__
#define CONCAT(a, ...) CONCATX(a, __VA_ARGS__)
#define EVAL(...)  EVAL1(EVAL1(EVAL1(EVAL1(__VA_ARGS__))))
#define EVAL1(...) EVAL2(EVAL2(EVAL2(EVAL2(__VA_ARGS__))))
#define EVAL2(...) __VA_ARGS__
#define DEC_1 0
#define DEC_2 1
#define DEC_3 2
#define DEC_4 3
#define DEC_5 4
#define DEC_6 5
#define DEC_7 6
#define DEC_8 7
#define DEC(N) CONCAT(DEC_, N)
#define SECOND_ARG(_, val, ...) val
#define SOME_CHECK_0 ~, 0
#define GET_SECOND_ARG(...) SECOND_ARG(__VA_ARGS__, SOME,)
#define SOME_OR_0(N) GET_SECOND_ARG(CONCAT(SOME_CHECK_, N))
#define EMPTY(...)
#define DEFER(...) __VA_ARGS__ EMPTY()
#define REPEAT_NAME_0() REPEAT_0
#define REPEAT_NAME_SOME() REPEAT_SOME
#define REPEAT_0(...)
#define REPEAT_SOME(N, stuff) DEFER(CONCAT(REPEAT_NAME_, SOME_OR_0(DEC(N))))()(DEC(N), stuff) stuff
#define REPEAT(N, stuff) EVAL(REPEAT_SOME(N, stuff))

#ifndef TIMES
#define TIMES 3
#endif
#ifndef WORDS
#define WORDS 4
#endif

unsigned sum(unsigned x)
{
    return REPEAT(TIMES, x +) 0;
}

/* result = left + right over WORDS words; returns the carry. */
unsigned vli_add(unsigned *result, const unsigned *left, const unsigned *right)
{
    unsigned carry;
    unsigned left_word;
    unsigned right_word;

    __asm__ volatile (
        ".syntax unified \n"
        "movs %[carry], #0 \n"
        "ldmia %[lptr]!, {%[left]} \n"
        "ldmia %[rptr]!, {%[right]} \n"
        "adds %[left], %[right] \n"
        "stmia %[dptr]!, {%[left]} \n"
        REPEAT(DEC(WORDS),
            "ldmia %[lptr]!, {%[left]} \n"
            "ldmia %[rptr]!, {%[right]} \n"
            "adcs %[left], %[right] \n"
            "stmia %[dptr]!, {%[left]} \n")
        "adcs %[carry], %[carry] \n"
        : [dptr] "+l" (result), [lptr] "+l" (left), [rptr] "+l" (right),
          [carry] "=&l" (carry), [left] "=&l" (left_word), [right] "=&l" (right_word)
        :
        : "cc", "memory"
    );
    return carry;
}
