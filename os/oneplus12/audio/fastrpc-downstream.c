/*
 * Kernel interface layer for Qualcomm's open source fastrpc library.
 *
 * The library (github.com/qualcomm/fastrpc) speaks the upstream Linux FastRPC
 * interface. The OnePlus 12 kernel has Qualcomm's older adsprpc driver, whose
 * calls have other numbers and layouts. This file replaces the library's
 * src/fastrpc_ioctl.c and provides what the audio process on the ADSP needs:
 * sessions, calls, and memory mapping. Everything else reports "unsupported",
 * which the library already handles.
 *
 * The layouts below are the 64-bit ones from the driver's
 * include/uapi/fastrpc_shared.h and dsp/adsprpc_shared.h.
 */
#include <errno.h>
#include <stdlib.h>
#include <string.h>
#include <sys/ioctl.h>

#include "AEEStdErr.h"
#include "HAP_farf.h"
#include "fastrpc_internal.h"
#include "fastrpc_notif.h"
#include "remote.h"

struct ds_buf {
  void *pv;
  size_t len;
};

struct ds_invoke_crc {
  uint32_t handle;
  uint32_t sc;
  struct ds_buf *pra;
  int *fds;
  unsigned int *attrs;
  unsigned int *crc;
};

struct ds_init_attrs {
  uint32_t flags;
  uintptr_t file;
  uint32_t filelen;
  int32_t filefd;
  uintptr_t mem;
  uint32_t memlen;
  int32_t memfd;
  /* The driver nests the fields above in their own structure. */
  int attrs;
  unsigned int siglen;
};

struct ds_mmap_64 {
  int fd;
  uint32_t flags;
  uint64_t vaddrin;
  size_t size;
  uint64_t vaddrout;
};

struct ds_munmap_64 {
  uint64_t vaddrout;
  size_t size;
};

struct ds_munmap_fd {
  int fd;
  uint32_t flags;
  uintptr_t va;
  ssize_t len;
};

struct ds_mem_map {
  int version;
  union {
    struct {
      int fd;
      int offset;
      uint32_t flags;
      int attrs;
      uintptr_t vaddrin;
      size_t length;
      uint64_t vaddrout;
    } m;
    int reserved[14];
  };
};

struct ds_mem_unmap {
  int version;
  union {
    struct {
      int fd;
      uint64_t vaddr;
      size_t length;
    } um;
    int reserved[10];
  };
};

struct ds_invoke2 {
  uint32_t req;
  uintptr_t invparam;
  uint32_t size;
  int err;
};

_Static_assert(sizeof(struct ds_buf) == 16, "remote_arg layout");
_Static_assert(sizeof(struct ds_invoke_crc) == 40, "invoke layout");
_Static_assert(sizeof(struct ds_init_attrs) == 48, "init layout");
_Static_assert(sizeof(struct ds_mmap_64) == 32, "mmap layout");
_Static_assert(sizeof(struct ds_mem_map) == 64, "mem_map layout");
_Static_assert(sizeof(struct ds_mem_unmap) == 48, "mem_unmap layout");
_Static_assert(sizeof(struct ds_invoke2) == 24, "invoke2 layout");

#define DS_SETMODE _IOWR('R', 5, uint32_t)
#define DS_GETINFO _IOWR('R', 8, uint32_t)
#define DS_INIT_ATTRS _IOWR('R', 10, struct ds_init_attrs)
#define DS_INVOKE_CRC _IOWR('R', 11, struct ds_invoke_crc)
#define DS_MUNMAP_FD _IOWR('R', 13, struct ds_munmap_fd)
#define DS_MMAP_64 _IOWR('R', 14, struct ds_mmap_64)
#define DS_MUNMAP_64 _IOWR('R', 15, struct ds_munmap_64)
#define DS_INVOKE2 _IOWR('R', 18, struct ds_invoke2)
#define DS_MEM_MAP _IOWR('R', 19, struct ds_mem_map)
#define DS_MEM_UNMAP _IOWR('R', 20, struct ds_mem_unmap)

#define DS_INVOKE2_SESS_INFO 6
#define DS_ATTR_NOVA 0x1

int ioctl_init(int dev, uint32_t flags, int attr, unsigned char *shell,
               int shelllen, int shellfd, char *mem, int memlen, int memfd,
               int tessiglen) {
  struct ds_init_attrs init = {
      .flags = flags,
      .file = (uintptr_t)shell,
      .filelen = shelllen,
      .filefd = shellfd,
      .mem = (uintptr_t)mem,
      .memlen = memlen,
      /* The library passes 0 for "no memory handle"; 0 is a valid handle. */
      .memfd = mem ? memfd : -1,
      .attrs = attr,
      .siglen = tessiglen,
  };
  return ioctl(dev, DS_INIT_ATTRS, &init);
}

int ioctl_invoke(int dev, int req, remote_handle handle, uint32_t sc, void *pra,
                 int *fds, unsigned int *attrs, unsigned int *crc,
                 uint64_t *perf_kernel, uint64_t *perf_dsp) {
  const struct fastrpc_invoke_args *args = pra;
  const int bufs = REMOTE_SCALARS_INBUFS(sc) + REMOTE_SCALARS_OUTBUFS(sc);
  const int total = bufs + REMOTE_SCALARS_INHANDLES(sc) +
                    REMOTE_SCALARS_OUTHANDLES(sc);
  struct ds_invoke_crc invoke = {.handle = handle, .sc = sc};
  struct ds_buf *list = NULL;
  int err, saved;

  (void)fds;
  (void)attrs;
  (void)perf_kernel;
  (void)perf_dsp;
  if (req < INVOKE || req > INVOKE_CRC)
    return AEE_EUNSUPPORTED;
  if (total > 0) {
    /* One block: the arguments, then their file handles, then attributes. */
    list = calloc(total, sizeof(*list) + sizeof(int) + sizeof(unsigned int));
    if (!list) {
      errno = ENOMEM;
      return -1;
    }
    invoke.pra = list;
    invoke.fds = (int *)(list + total);
    invoke.attrs = (unsigned int *)(invoke.fds + total);
    for (int i = 0; i < total; i++) {
      unsigned int attr = args[i].attr;

      if (attr & FASTRPC_ATTR_NOVA)
        attr = (attr & ~FASTRPC_ATTR_NOVA) | DS_ATTR_NOVA;
      list[i].pv = (void *)(uintptr_t)args[i].ptr;
      list[i].len = args[i].length;
      invoke.fds[i] = args[i].fd;
      invoke.attrs[i] = attr;
    }
  }
  invoke.crc = crc;
  err = ioctl(dev, DS_INVOKE_CRC, &invoke);
  saved = errno;
  free(list);
  errno = saved;
  return err;
}

int ioctl_mmap(int dev, int req, uint32_t flags, int attr, int fd, int offset,
               size_t len, uintptr_t vaddrin, uint64_t *vaddrout) {
  int err;

  switch (req) {
  case MEM_MAP: {
    struct ds_mem_map map = {0};

    map.m.fd = fd;
    map.m.offset = offset;
    map.m.flags = flags;
    map.m.attrs = attr;
    map.m.vaddrin = vaddrin;
    map.m.length = len;
    err = ioctl(dev, DS_MEM_MAP, &map);
    *vaddrout = map.m.vaddrout;
    return err;
  }
  case MMAP:
  case MMAP_64: {
    struct ds_mmap_64 map = {
        .fd = fd, .flags = flags, .vaddrin = vaddrin, .size = len};

    err = ioctl(dev, DS_MMAP_64, &map);
    *vaddrout = map.vaddrout;
    return err;
  }
  default:
    FARF(ERROR, "ERROR: %s Invalid request passed %d", __func__, req);
    return AEE_EBADPARM;
  }
}

int ioctl_munmap(int dev, int req, int attr, void *buf, int fd, int len,
                 uint64_t vaddr) {
  switch (req) {
  case MEM_UNMAP: {
    struct ds_mem_unmap unmap = {0};

    unmap.um.fd = fd;
    unmap.um.vaddr = vaddr;
    unmap.um.length = len;
    return ioctl(dev, DS_MEM_UNMAP, &unmap);
  }
  case MUNMAP_FD: {
    struct ds_munmap_fd unmap = {
        .fd = fd, .flags = attr, .va = (uintptr_t)buf, .len = len};

    return ioctl(dev, DS_MUNMAP_FD, &unmap);
  }
  case MUNMAP:
  case MUNMAP_64: {
    struct ds_munmap_64 unmap = {.vaddrout = vaddr, .size = (size_t)len};

    return ioctl(dev, DS_MUNMAP_64, &unmap);
  }
  default:
    FARF(ERROR, "ERROR: %s Invalid request passed %d", __func__, req);
    return AEE_EBADPARM;
  }
}

/* The library numbers DSPs itself (2000 is the ADSP). The driver knows only the
 * old numbers, where the ADSP is 0. */
static uint32_t driver_domain(uint32_t domain) {
  fastrpc_domain_internal known;

  if (IS_DYNAMIC_DOMAIN_ID(domain) &&
      fastrpc_get_domain_by_logical_id((int)domain, &known) &&
      known.legacy_domain_id >= 0)
    return (uint32_t)known.legacy_domain_id;
  return domain;
}

/* The driver reads the DSP's number from `info` and picks its channel. */
int ioctl_getinfo(int dev, uint32_t *info) {
  *info = driver_domain(*info);
  return ioctl(dev, DS_GETINFO, info);
}

int ioctl_session_info(int dev, struct fastrpc_proc_sess_info *sess_info) {
  struct ds_invoke2 invoke = {
      .req = DS_INVOKE2_SESS_INFO,
      .invparam = (uintptr_t)sess_info,
      .size = sizeof(*sess_info),
  };

  sess_info->domain_id = driver_domain(sess_info->domain_id);
  return ioctl(dev, DS_INVOKE2, &invoke);
}

/* Optional features are all off, so no question has to reach the DSP. */
int ioctl_getdspinfo(int dev, int domain, uint32_t attr, uint32_t *capability) {
  (void)dev;
  (void)domain;
  (void)attr;
  *capability = 0;
  return AEE_SUCCESS;
}

int ioctl_setmode(int dev, int mode) {
  return ioctl(dev, DS_SETMODE, (unsigned long)mode);
}

int ioctl_control(int dev, int req, void *c) { return AEE_EUNSUPPORTED; }

int ioctl_invoke2_notif(int dev, int *domain, int *session, int *status) {
  return AEE_EUNSUPPORTED;
}

int ioctl_getperf(int dev, int key, void *data, int *datalen) {
  return AEE_EUNSUPPORTED;
}

int ioctl_signal_create(int dev, uint32_t signal, uint32_t flags) {
  return AEE_EUNSUPPORTED;
}

int ioctl_signal_destroy(int dev, uint32_t signal) { return AEE_EUNSUPPORTED; }

int ioctl_signal_signal(int dev, uint32_t signal) { return AEE_EUNSUPPORTED; }

int ioctl_signal_wait(int dev, uint32_t signal, uint32_t timeout_usec) {
  return AEE_EUNSUPPORTED;
}

int ioctl_signal_cancel_wait(int dev, uint32_t signal) {
  return AEE_EUNSUPPORTED;
}

int ioctl_sharedbuf(int dev, struct fastrpc_proc_sharedbuf_info *info) {
  return AEE_EUNSUPPORTED;
}

int ioctl_optimization(int dev, uint32_t max_concurrency) {
  return AEE_EUNSUPPORTED;
}

int ioctl_mdctx_manage(int dev, int req, void *user_ctx,
                       unsigned int *domain_ids, unsigned int num_domain_ids,
                       uint64_t *ctx) {
  return AEE_EUNSUPPORTED;
}

int fastrpc_async_get_status(fastrpc_async_jobid jobid, int timeout_us,
                             int *result) {
  return AEE_EUNSUPPORTED;
}

int fastrpc_release_async_job(fastrpc_async_jobid jobid) {
  return AEE_EUNSUPPORTED;
}
