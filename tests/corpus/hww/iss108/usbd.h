/* Issue #108: two units named usb.c (in different directories) and a third unit with a
   file-scope static of the same name as one of them.  Which static is which in the image
   is decided by what the code accesses, not by the files' names. */
typedef struct usbd_device usbd_device;
struct usbd_driver {
  usbd_device *(*init)(void);
  void (*poll)(usbd_device *dev);
};
struct usbd_device {
  const struct usbd_driver *driver;
#ifdef SAME_SIZE
#else
  unsigned int state[62];
#endif
};
usbd_device *usbd_init(const struct usbd_driver *driver);
void usbd_poll(usbd_device *dev);
extern const struct usbd_driver f107_driver;
