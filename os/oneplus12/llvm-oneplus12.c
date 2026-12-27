/*
 * Loaded into the desktop's programs with LD_PRELOAD on the OnePlus 12.
 *
 * LLVM chooses instructions from the CPU's model name. The Cortex-X4, A720 and
 * A520 cores normally have SVE2, but it is not enabled on this phone, so Mesa's
 * software renderer dies with SIGILL. Report a similar core without SVE.
 */
#include <stddef.h>

struct string_ref {
    const char *data;
    size_t length;
};

/* llvm::sys::getHostCPUName() */
struct string_ref _ZN4llvm3sys14getHostCPUNameEv(void) {
    static const char name[] = "cortex-a78";
    return (struct string_ref){name, sizeof(name) - 1};
}
