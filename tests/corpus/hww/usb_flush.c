/* The STM32 HAL's USB_FlushRxFifo (Trezor Safe 3 bootloader): a count going up to a bound,
 * which the binary keeps as a count going down to zero (`subs r1, #1; beq`), and a volatile
 * register read each round.  The mutants change the bound or the test, or read the
 * register once. */
#include <stdint.h>

typedef struct {
    volatile uint32_t GOTGCTL, GOTGINT, GAHBCFG, GUSBCFG, GRSTCTL;
} usb_t;

int flush_rx(usb_t *usb)
{
    uint32_t count = 0;

    usb->GRSTCTL = 0x10U;
#if MUTANT == 3
    uint32_t status = usb->GRSTCTL;
#endif

    do {
#if MUTANT == 1
        if (++count > 200001U)
#elif MUTANT == 2
        if (++count >= 200000U)
#else
        if (++count > 200000U)
#endif
        {
            return 3;
        }
#if MUTANT == 3
    } while ((status & 0x10U) == 0x10U);
#else
    } while ((usb->GRSTCTL & 0x10U) == 0x10U);
#endif

    return 0;
}
