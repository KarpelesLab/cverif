/* cverif issue #272 (Trezor One legacy firmware 1.14.3, GCC 13, the stack protector): the
 * guard is given its address by the linker script, an absolute symbol at the top of the
 * stack, in no section of the image (`__stack_chk_guard = _ram_end - 8`), which overrides
 * the definition below.  `oled_refresh` ends in a call the compiler makes a sibling call,
 * with its check before it (`b gpio_clear`), and its callers have a local that a call made
 * before `oled_refresh` was given, as `fsm_msgRebootToBootloader` and `protectPinUiCallback`
 * have.  The functions declared and not defined here have no source under proof: they may
 * change the guard. */
/* (No header: the types are the same on every machine that reads this file.) */
typedef unsigned char uint8_t;
typedef unsigned short uint16_t;
typedef unsigned int uint32_t;
#define NULL ((void *)0)

uint32_t __stack_chk_guard;

void __attribute__((noreturn)) __stack_chk_fail(void)
{
    for (;;)
        ;
}

void gpio_set(uint32_t port, uint16_t pins);
void gpio_clear(uint32_t port, uint16_t pins);
void spi_send(uint32_t spi, uint16_t data);
void spi_block(const uint8_t *data, uint32_t len);
void usb_poll(void);
void draw(const char *text);
void wipe(void *p, uint32_t n);

#define SPI 0x40013000u
#define PORT 0x40020400u

uint8_t oled_buffer[4];

/* Its last call can be made after its frame is released: it is given no object of it. */
void oled_refresh(void)
{
    uint8_t s[3] = {0x00, 0x10, 0x40};
    for (int i = 0; i < 3; i++)
        spi_send(SPI, s[i]);
    gpio_set(PORT, 1);
    for (int i = 0; i < 4; i++)
        spi_send(SPI, oled_buffer[i]);
    gpio_clear(PORT, 1);
}

/* No local of the caller can be reached while oled_refresh runs. */
void reboot(uint32_t how)
{
    uint8_t key[8];
    key[0] = (uint8_t)how;
    key[7] = (uint8_t)(how >> 8);
    usb_poll();
    oled_refresh();
    wipe(key, sizeof(key));
}

/* A local of the caller was given away before oled_refresh runs, and the caller makes
   another call after it. */
void reboot_to_bootloader(uint32_t how)
{
    char line[8];
    line[0] = (char)('a' + (how & 15));
    line[1] = 0;
    draw(line);
    oled_refresh();
    wipe(oled_buffer, sizeof(oled_buffer));
}

/* The same, and oled_refresh is the last thing the caller does. */
void pin_ui(uint32_t wait)
{
    char secstrbuf[8];
    secstrbuf[0] = (char)('0' + (wait & 7));
    secstrbuf[1] = 0;
    draw(secstrbuf);
    oled_refresh();
}

/* Its last call is given an object of its caller, which outlives its own frame. */
void finish(uint8_t *out)
{
    uint8_t s[3] = {0x01, 0x11, 0x41};
    for (int i = 0; i < 3; i++)
        spi_send(SPI, s[i]);
    wipe(out, 8);
}

void finish_key(uint32_t how)
{
    uint8_t key[8];
    key[0] = (uint8_t)how;
    key[7] = (uint8_t)(how >> 8);
    finish(key);
    usb_poll();
}

/* Its last call can reach an object of its own frame, given away before: the frame cannot
   be released before that call. */
void oled_status(void)
{
    uint8_t s[3] = {0x02, 0x12, 0x42};
    spi_block(s, 3);
    gpio_clear(PORT, 2);
}

void status_ui(uint32_t wait)
{
    char text[8];
    text[0] = (char)('0' + (wait & 7));
    text[1] = 0;
    draw(text);
    oled_status();
}

/* Its last call is given an object of its own frame. */
void oled_block(void)
{
    uint8_t s[3] = {0x03, 0x13, 0x43};
    usb_poll();
    spi_block(s, 3);
}

void block_ui(uint32_t wait)
{
    char text[8];
    text[0] = (char)('0' + (wait & 7));
    text[1] = 0;
    draw(text);
    oled_block();
}

/* Its last call, which has a source, is given an object of its caller and nothing of its
   own frame. */
__attribute__((noinline)) void mark(uint8_t *out)
{
    out[0] = 0x55;
    oled_buffer[1]++;
}

__attribute__((noinline)) void finish_mark(uint8_t *out)
{
    uint8_t s[3] = {0x05, 0x15, 0x45};
    for (int i = 0; i < 3; i++)
        spi_send(SPI, s[i]);
    mark(out);
}

void mark_ui(uint32_t how)
{
    uint8_t key[8];
    key[0] = (uint8_t)how;
    key[7] = (uint8_t)(how >> 8);
    finish_mark(key);
    wipe(key, sizeof(key));
}

/* Its last call, which has a source, is given an object of its caller in which it finds
   an object of the function's own frame: that frame cannot be released before the call. */
__attribute__((noinline)) void slot_set(uint8_t **slot)
{
    (*slot)[0] = 0x55;
    oled_buffer[2]++;
}

__attribute__((noinline)) void slot_fill(uint8_t **slot)
{
    uint8_t s[3] = {0x04, 0x14, 0x44};
    usb_poll();
    *slot = s;
    slot_set(slot);
}

void slot_ui(void)
{
    uint8_t *p;
    slot_fill(&p);
}

/* The address of an object of a function that has returned is left in an object of the
   caller: it keeps no frame, and the last call of the function followed next, which has a
   source and is given that object of the caller, can be made after its frame is released. */
__attribute__((noinline)) void mark_slot(uint8_t **slot)
{
    *slot = NULL;
    oled_buffer[3]++;
}

__attribute__((noinline)) void finish_slot(uint8_t **slot)
{
    uint8_t s[3] = {0x06, 0x16, 0x46};
    for (int i = 0; i < 3; i++)
        spi_send(SPI, s[i]);
    mark_slot(slot);
}

void stale_ui(void)
{
    uint8_t *p;
    slot_fill(&p);
    finish_slot(&p);
    usb_poll();
}

/* A store that may reach any word of the table, where one build puts the guard. */
uint32_t table[4];

void set_table(uint32_t i, uint32_t v)
{
    table[i & 3] = v;
}

/* A store through a pointer of unknown place: over the guard too, and the check of the
   function then fails unless it stored what was there. */
void poke(uint32_t *p, uint32_t v)
{
    *p = v;
}

/* A store into a structure of unknown place: over the guard too, unless the image shows
   the guard to be a word of its own. */
struct record {
    uint32_t data[31];
};

void put_record(struct record *out, uint32_t v)
{
    out->data[5] = v;
}
