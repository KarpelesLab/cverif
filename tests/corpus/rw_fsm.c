/* State machines: enum + switch, a table of handlers, an X-macro event list, a command parser. */
#include "rw_common.h"

#define EVENT_LIST(X)                                                                              \
    X(EV_NONE)                                                                                     \
    X(EV_BUTTON)                                                                                   \
    X(EV_TIMEOUT)                                                                                  \
    X(EV_ERROR)                                                                                    \
    X(EV_RESET)

#define AS_ENUM(name) name,
typedef enum { EVENT_LIST(AS_ENUM) EV_COUNT } event_t;

#define AS_NAME(name) #name,
static const char *const event_names[] = {EVENT_LIST(AS_NAME)};
_Static_assert(ARRAY_SIZE(event_names) == EV_COUNT, "one name per event");

const char *event_name(unsigned ev) { return ev < EV_COUNT ? event_names[ev] : "?"; }
char event_initial(unsigned ev) { return ev < EV_COUNT ? event_names[ev][3] : '?'; }

typedef enum { ST_IDLE, ST_ARMED, ST_RUNNING, ST_FAULT, ST_COUNT } state_t;

typedef struct machine {
    state_t state;
    uint8_t retries;
    uint16_t runs;
} machine_t;

extern void motor_set(int on);
extern void alarm_raise(int code);

state_t fsm_next(state_t s, event_t ev) {
    switch (s) {
    case ST_IDLE:
        if (ev == EV_BUTTON)
            return ST_ARMED;
        break;
    case ST_ARMED:
        switch (ev) {
        case EV_BUTTON:
            return ST_RUNNING;
        case EV_TIMEOUT:
            return ST_IDLE;
        case EV_ERROR:
            return ST_FAULT;
        default:
            break;
        }
        break;
    case ST_RUNNING:
        if (ev == EV_TIMEOUT || ev == EV_BUTTON)
            return ST_IDLE;
        if (ev == EV_ERROR)
            return ST_FAULT;
        break;
    case ST_FAULT:
        if (ev == EV_RESET)
            return ST_IDLE;
        break;
    default:
        break;
    }
    return s;
}

void fsm_step(machine_t *m, event_t ev) {
    state_t next = fsm_next(m->state, ev);
    if (next == m->state)
        return;
    if (next == ST_RUNNING) {
        motor_set(1);
        m->runs++;
    } else if (m->state == ST_RUNNING) {
        motor_set(0);
    }
    if (next == ST_FAULT) {
        if (m->retries < 3)
            m->retries++;
        alarm_raise(m->retries);
    }
    m->state = next;
}

/* ---- table-driven dispatch ---- */

typedef int (*handler_fn)(machine_t *m, int arg);

static int on_idle(machine_t *m, int arg) {
    UNUSED(m);
    return arg;
}
static int on_armed(machine_t *m, int arg) { return m->retries + arg; }
static int on_running(machine_t *m, int arg) { return m->runs * 2 - arg; }
static int on_fault(machine_t *m, int arg) {
    m->retries = 0;
    return -arg;
}

static const handler_fn handlers[ST_COUNT] = {
    [ST_IDLE] = on_idle,
    [ST_ARMED] = on_armed,
    [ST_RUNNING] = on_running,
    [ST_FAULT] = on_fault,
};

int fsm_dispatch(machine_t *m, int arg) {
    if ((unsigned)m->state >= ST_COUNT)
        return 0;
    return handlers[m->state](m, arg);
}

/* ---- transition table as data ---- */

static const uint8_t transitions[ST_COUNT][EV_COUNT] = {
    [ST_IDLE] = {[EV_NONE] = ST_IDLE, [EV_BUTTON] = ST_ARMED, [EV_TIMEOUT] = ST_IDLE, [EV_ERROR] = ST_IDLE, [EV_RESET] = ST_IDLE},
    [ST_ARMED] = {ST_ARMED, ST_RUNNING, ST_IDLE, ST_FAULT, ST_ARMED},
    [ST_RUNNING] = {ST_RUNNING, ST_IDLE, ST_IDLE, ST_FAULT, ST_RUNNING},
    [ST_FAULT] = {[0 ... EV_ERROR] = ST_FAULT, [EV_RESET] = ST_IDLE},
};

unsigned fsm_table_next(unsigned s, unsigned ev) {
    if (s >= ST_COUNT || ev >= EV_COUNT)
        return ST_FAULT;
    return transitions[s][ev];
}

/* ---- single-character command parser ---- */

typedef struct {
    int32_t value;
    uint8_t ndigits;
    bool negative;
    char cmd;
} parser_t;

enum parse_result { PARSE_MORE = 0, PARSE_DONE = 1, PARSE_ERROR = -1 };

int parser_feed(parser_t *p, char c) {
    switch (c) {
    case '0' ... '9':
        if (p->ndigits >= 6)
            return PARSE_ERROR;
        p->value = p->value * 10 + (c - '0');
        p->ndigits++;
        return PARSE_MORE;
    case '-':
        if (p->ndigits || p->negative)
            return PARSE_ERROR;
        p->negative = true;
        return PARSE_MORE;
    case 'a' ... 'z':
        c = (char)(c - 'a' + 'A');
        /* fall through */
    case 'A' ... 'Z':
        if (p->cmd)
            return PARSE_ERROR;
        p->cmd = c;
        return PARSE_MORE;
    case ' ':
    case '\t':
        return PARSE_MORE;
    case '\r':
    case '\n':
        if (!p->cmd)
            return PARSE_ERROR;
        if (p->negative)
            p->value = -p->value;
        return PARSE_DONE;
    default:
        return PARSE_ERROR;
    }
}

int hex_digit(char c) {
    if (c >= '0' && c <= '9')
        return c - '0';
    c |= 0x20;
    if (c >= 'a' && c <= 'f')
        return c - 'a' + 10;
    return -1;
}

bool is_ident_char(char c) { return (c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z') || (c >= '0' && c <= '9') || c == '_'; }
char to_upper(char c) { return (c >= 'a' && c <= 'z') ? (char)(c - 32) : c; }

/* Protocol framing: SLIP-style escape decoder, one byte at a time. */
enum { SLIP_END = 0xc0, SLIP_ESC = 0xdb, SLIP_ESC_END = 0xdc, SLIP_ESC_ESC = 0xdd };

int slip_decode(bool *escaped, uint8_t in) {
    if (*escaped) {
        *escaped = false;
        if (in == SLIP_ESC_END)
            return SLIP_END;
        if (in == SLIP_ESC_ESC)
            return SLIP_ESC;
        return -2;
    }
    if (in == SLIP_ESC) {
        *escaped = true;
        return -1;
    }
    if (in == SLIP_END)
        return -3;
    return in;
}
