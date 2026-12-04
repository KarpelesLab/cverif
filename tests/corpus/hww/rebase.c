/* Peripheral registers at an address read from memory (libopencm3's usb_dwc_common.c:
 * `#define REBASE(x) MMIO32((x) + usbd_dev->driver->base_address)`). */
#include <stdint.h>

#define MMIO32(addr) (*(volatile uint32_t *)(addr))

struct driver {
    void (*poll)(void);
    uint32_t base_address;
};

typedef struct dev {
    uint32_t pad[3];
    const struct driver *driver;
    uint32_t *counter;
    void (*cb)(void);
} dev_t;

#define REBASE(x) MMIO32((x) + (usbd_dev->driver->base_address))
#define DIEPCTL(ep) (0x900 + 0x20 * (ep))
#define DOEPCTL(ep) (0xB00 + 0x20 * (ep))

/* At ep == 0 the binary addresses the register with a constant offset. */
void stall_set(dev_t *const usbd_dev, const uint8_t addr, const uint8_t stall)
{
    const uint8_t ep = addr & 0x7fU;
    const uint8_t dir = addr & 0x80U;
    if (ep == 0U) {
        if (stall)
            REBASE(DIEPCTL(ep)) |= 1u << 21;
        else
            REBASE(DIEPCTL(ep)) &= ~(1u << 21);
    } else if (dir == 0U) {
        if (stall)
            REBASE(DOEPCTL(ep)) |= 1u << 21;
        else
            REBASE(DOEPCTL(ep)) &= ~(1u << 21);
#if MUTANT == 1
        REBASE(DIEPCTL(ep)) |= 1u << 28;
#else
        REBASE(DOEPCTL(ep)) |= 1u << 28;
#endif
    } else {
        if (stall)
            REBASE(DIEPCTL(ep)) |= 1u << 21;
        else
            REBASE(DIEPCTL(ep)) &= ~(1u << 21);
        REBASE(DIEPCTL(ep)) |= 1u << 28;
    }
}

/* A counter is stored through a pointer between two register accesses: a `uint32_t` store
 * leaves the pointer `driver` as it was, not `base_address`. */
void poll(dev_t *usbd_dev)
{
    uint32_t st = REBASE(0x14);
    if (st & 1u) {
        *usbd_dev->counter += 1;
        REBASE(0x14) = 1u;
    }
#if MUTANT == 2
    uint32_t base = usbd_dev->driver->base_address;
    *usbd_dev->counter += 0x100;
    MMIO32(base + 0x18) |= 8u;
#else
    *usbd_dev->counter += 0x100;
    REBASE(0x18) |= 8u;
#endif
}
