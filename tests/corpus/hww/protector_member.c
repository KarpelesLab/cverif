/* The compiler's implicit guard read names a global object. A pointer to
 * the output record cannot place one of its members there (#110). */
unsigned __stack_chk_guard;
void __attribute__((noreturn)) __stack_chk_fail(void) {
    for (;;)
        ;
}

typedef struct { unsigned data[31]; } Record;

void assign_record(Record *out, unsigned x) {
    out->data[5] = x;
}

void assign_word(unsigned *out, unsigned x) {
    *out = x;
}
