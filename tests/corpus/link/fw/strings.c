#include "board.h"

/* String literals whose bytes occur more than once in the image, so that where a literal
 * lives cannot be found by searching for its contents. */

/* An object with the same bytes as a literal used below. */
const char g_banner[] = "ready";

#if MUTANT == 4
const char *str_ready(void) { return "reedy"; }
#else
const char *str_ready(void) { return "ready"; }
#endif

/* The linker may store this one as the tail of the next. */
const char *str_tail(void) { return "world"; }
const char *str_full(void) { return "hello world"; }

const char *const g_words[2] = {"world", "hello world"};
int str_pick(unsigned i) { return g_words[i & 1][0]; }

struct entry {
    const char *name;
    int value;
};
/* "busy" is also a literal of app.c. */
#if MUTANT == 5
static const struct entry entries[2] = {{"ready", 1}, {"bust", 2}};
#else
static const struct entry entries[2] = {{"ready", 1}, {"busy", 2}};
#endif
const char *str_entry(unsigned i) { return entries[i & 1].name; }
int str_value(unsigned i) { return entries[i & 1].value; }

char str_banner(unsigned i) { return g_banner[i % 5]; }

void str_say(void) { uart_puts("hello world"); }
