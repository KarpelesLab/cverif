#include "../usbd.h"
static usbd_device *usbd_dev;
#if defined(MUTANT) && defined(LIB_DEV)
/* The other usb.c's object (lib/usb.c's `usbd_dev`), under a name of its own. */
extern char lib_object[];
#define DEV (*(usbd_device **)lib_object)
#elif defined(MUTANT)
/* The other unit's object (usb_f107.c's `usbd_dev`), under a name of its own. */
extern char f107_object[];
#define DEV (*(usbd_device **)f107_object)
#else
#define DEV usbd_dev
#endif
void _start(void) {}
void usbInit(void) { usbd_dev = usbd_init(&f107_driver); }
void usbPoll(void) { usbd_poll(DEV); }
int usbReady(void) { return usbd_dev != 0; }
