/* An element of an array that is a member of a structure, accessed through a subscript,
 * lies within that array (C11 6.5.6p8, J.2): GCC keeps the count that follows the array
 * in a register across a store through `items[count]` (#98).  MUTANT selects a wrong
 * binary (or, for 2, another order the C standard allows). */
typedef __SIZE_TYPE__ size_t;
char *strncpy(char *, const char *, size_t);

#ifndef MUTANT
#define MUTANT 0
#endif

struct item { unsigned offset; char version[32]; };
struct info { struct item items[6]; unsigned count; } info;

const char *format_ver(unsigned v);

void add_item(unsigned v)
{
#if MUTANT == 1
    /* info.count read once, before the call that may change it, and used after it */
    unsigned c = info.count;
    strncpy(info.items[c].version, format_ver(v), sizeof info.items[0].version);
    info.items[c].offset = v;
    info.count = c + 1;
#elif MUTANT == 2
    /* the other order of the arguments: the call first, then info.count */
    const char *s = format_ver(v);
    strncpy(info.items[info.count].version, s, sizeof info.items[0].version);
    info.items[info.count].offset = v;
    info.count++;
#else
    strncpy(info.items[info.count].version, format_ver(v), sizeof info.items[0].version);
    info.items[info.count].offset = v;
    info.count++;
#endif
}

/* OneKey's check_file_contents: two versions, then the other members, then the count. */
struct entry { unsigned type; char cur[16]; char next[16]; unsigned offset; unsigned length; };
struct update { unsigned flags; struct entry items[4]; unsigned item_count; } update_info;

void add_entry(unsigned type, unsigned cur, unsigned next, unsigned off, unsigned len)
{
    strncpy(update_info.items[update_info.item_count].cur, format_ver(cur), sizeof update_info.items[0].cur);
    strncpy(update_info.items[update_info.item_count].next, format_ver(next), sizeof update_info.items[0].next);
    update_info.items[update_info.item_count].type = type;
    update_info.items[update_info.item_count].offset = off;
    update_info.items[update_info.item_count].length = len;
    update_info.item_count++;
}

/* The count right after the array: its last element is next to it. */
struct queue { unsigned a[4]; unsigned n; } queue;

void put(unsigned v)
{
#if MUTANT == 3
    /* wrong for the last element only */
    unsigned n = queue.n;
    queue.a[n] = n == 3 ? v + 1 : v;
    queue.n = n + 1;
#else
    queue.a[queue.n] = v;
    queue.n++;
#endif
}

/* A trailing array may be accessed past its declared length (the struct hack). */
struct msg { unsigned len; unsigned char d[1]; };

unsigned poke(struct msg *m)
{
    m->d[5] = 1;
#if MUTANT == 4
    return 2;
#else
    return m->d[5];
#endif
}
