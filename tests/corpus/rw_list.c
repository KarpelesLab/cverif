/* Pointer-heavy code: intrusive lists over a static pool, a priority queue, a timer wheel. */
#include "rw_common.h"

typedef struct list_node {
    struct list_node *next, *prev;
} list_node_t;

void list_init(list_node_t *head) {
    head->next = head;
    head->prev = head;
}
bool list_empty(const list_node_t *head) { return head->next == head; }

void list_add_tail(list_node_t *head, list_node_t *n) {
    list_node_t *last = head->prev;
    n->next = head;
    n->prev = last;
    last->next = n;
    head->prev = n;
}

void list_del(list_node_t *n) {
    n->prev->next = n->next;
    n->next->prev = n->prev;
    n->next = n;
    n->prev = n;
}

typedef struct task {
    uint8_t id;
    uint8_t priority;
    uint16_t period;
    list_node_t link;
    uint32_t next_run;
} task_t;

task_t *task_of(list_node_t *n) { return container_of(n, task_t, link); }
uint8_t task_id_of(list_node_t *n) { return container_of(n, task_t, link)->id; }

/* First task in the list, or NULL. */
task_t *task_first(list_node_t *head) {
    if (list_empty(head))
        return NULL;
    return container_of(head->next, task_t, link);
}

/* ---- static pool with a free list threaded through an index ---- */

#define POOL_SIZE 8
typedef struct block {
    union {
        uint8_t next_free;
        uint32_t payload[3];
    };
} block_t;

static block_t pool[POOL_SIZE];
static uint8_t free_head = 0xff;
static uint8_t pool_used;

void pool_init(void) {
    for (unsigned i = 0; i < POOL_SIZE; i++)
        pool[i].next_free = (uint8_t)(i + 1 < POOL_SIZE ? i + 1 : 0xff);
    free_head = 0;
    pool_used = 0;
}

block_t *pool_alloc(void) {
    if (free_head >= POOL_SIZE)
        return NULL;
    block_t *b = &pool[free_head];
    free_head = b->next_free;
    pool_used++;
    return b;
}

void pool_free(block_t *b) {
    unsigned idx = (unsigned)(b - pool);
    if (idx >= POOL_SIZE)
        return;
    b->next_free = free_head;
    free_head = (uint8_t)idx;
    pool_used--;
}

unsigned pool_in_use(void) { return pool_used; }

/* ---- singly linked stack ---- */

typedef struct snode {
    struct snode *next;
    int value;
} snode_t;

void stack_push(snode_t **top, snode_t *n) {
    n->next = *top;
    *top = n;
}

snode_t *stack_pop(snode_t **top) {
    snode_t *n = *top;
    if (n)
        *top = n->next;
    return n;
}

int stack_peek2(const snode_t *top) {
    if (!top || !top->next)
        return 0;
    return top->value + top->next->value;
}

/* Length of a list (input-dependent loop). */
unsigned stack_depth(const snode_t *top) {
    unsigned n = 0;
    for (; top; top = top->next)
        n++;
    return n;
}

/* ---- binary heap of four entries: sift-down written out ---- */

typedef struct {
    uint16_t key[4];
    uint8_t count;
} heap4_t;

static void swap_u16(uint16_t *a, uint16_t *b) {
    uint16_t t = *a;
    *a = *b;
    *b = t;
}

bool heap4_push(heap4_t *h, uint16_t key) {
    if (h->count >= 4)
        return false;
    unsigned i = h->count++;
    h->key[i] = key;
    while (i > 0) {
        unsigned parent = (i - 1) / 2;
        if (h->key[parent] <= h->key[i])
            break;
        swap_u16(&h->key[parent], &h->key[i]);
        i = parent;
    }
    return true;
}

uint16_t heap4_min(const heap4_t *h) { return h->count ? h->key[0] : 0xffff; }

void sort3(uint16_t v[3]) {
    if (v[0] > v[1])
        swap_u16(&v[0], &v[1]);
    if (v[1] > v[2])
        swap_u16(&v[1], &v[2]);
    if (v[0] > v[1])
        swap_u16(&v[0], &v[1]);
}

uint16_t median3(uint16_t a, uint16_t b, uint16_t c) {
    uint16_t v[3] = {a, b, c};
    sort3(v);
    return v[1];
}

/* ---- timer wheel: 8 slots, timers hashed by expiry ---- */

typedef struct wtimer {
    struct wtimer *next;
    uint32_t expires;
    void (*fn)(void *);
    void *arg;
} wtimer_t;

static wtimer_t *wheel[8];
static uint32_t wheel_now;

void wheel_add(wtimer_t *t, uint32_t delay) {
    t->expires = wheel_now + delay;
    wtimer_t **slot = &wheel[t->expires & 7];
    t->next = *slot;
    *slot = t;
}

/* Fire the first timer of the current slot if it is due. */
bool wheel_fire_one(void) {
    wtimer_t **slot = &wheel[wheel_now & 7];
    wtimer_t *t = *slot;
    if (!t || t->expires != wheel_now)
        return false;
    *slot = t->next;
    t->next = NULL;
    t->fn(t->arg);
    return true;
}

void wheel_tick(void) { wheel_now++; }
bool wheel_slot_empty(unsigned slot) { return wheel[slot & 7] == NULL; }
