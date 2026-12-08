#include "../usbd.h"
#ifdef LIB_DEV
/* A static of the same name and size in the other unit named usb.c: the files' names cannot
   tell the two apart, only the code that accesses them can. */
static usbd_device *usbd_dev;
#ifdef MUTANT
extern char lib_object[sizeof usbd_dev] __attribute__((alias("usbd_dev")));
#endif
void usbd_remember(usbd_device *dev) { usbd_dev = dev; }
usbd_device *usbd_last(void) { return usbd_dev; }
#endif
usbd_device *usbd_init(const struct usbd_driver *driver) { return driver->init(); }
void usbd_poll(usbd_device *dev) { dev->driver->poll(dev); }
