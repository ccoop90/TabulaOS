#define _GNU_SOURCE
#include <assert.h>
#include <setjmp.h>

#define getpid test_getpid
#define mount test_mount
#define open test_open
#define access test_access
#define fork test_fork
#define pause test_pause
#define main diagnostic_main
#include "../os/oneplus12/diagnostic-init.c"
#undef main
#undef pause
#undef fork
#undef access
#undef open
#undef mount
#undef getpid

static pid_t simulated_pid = 123;
static jmp_buf waiting;
static int mount_calls;
static int virtual_controller_present;
static int fork_calls;

pid_t test_getpid(void) {
    return simulated_pid;
}

int test_mount(const char *source, const char *target, const char *type,
               unsigned long flags, const void *data) {
    (void)source;
    (void)target;
    (void)type;
    (void)flags;
    (void)data;
    mount_calls++;
    return 0;
}

int test_open(const char *path, int flags, ...) {
    (void)path;
    (void)flags;
    errno = ENODEV;
    return -1;
}

int test_access(const char *path, int mode) {
    assert(mode == F_OK);
    if (strcmp(path, "/sys/class/udc/dummy_udc.0") == 0) {
        if (virtual_controller_present) {
            return 0;
        }
        errno = ENOENT;
        return -1;
    }
    assert(strcmp(path, "/dev/ttyGS0") == 0);
    return 0;
}

pid_t test_fork(void) {
    fork_calls++;
    return 42;
}

int test_pause(void) {
    longjmp(waiting, 1);
}

static void expect_pid1_wait(int argc, char **argv, int expected_forks) {
    simulated_pid = 1;
    mount_calls = 0;
    fork_calls = 0;
    if (setjmp(waiting) == 0) {
        (void)diagnostic_main(argc, argv);
        assert(!"PID 1 must not exit");
    }
    assert(mount_calls == 3);
    assert(fork_calls == expected_forks);
}

int main(void) {
    char *plain[] = {"init", NULL};
    char *forwarded[] = {"init", "nokaslr", "bootloader-option", NULL};
    char *self_test[] = {"init", "--self-test", NULL};
    char *virtual_usb[] = {"init", "--virtual-usb-test", NULL};
    assert(diagnostic_main(1, plain) == 1);
    assert(diagnostic_main(3, forwarded) == 1);
    assert(diagnostic_main(2, self_test) == 0);
    mount_calls = 0;
    assert(virtual_usb_report() == 1);
    assert(mount_calls == 0);
    virtual_controller_present = 1;
    assert(virtual_usb_report() == 1);
    assert(mount_calls == 0);
    expect_pid1_wait(3, forwarded, 0);
    expect_pid1_wait(2, self_test, 0);
    expect_pid1_wait(2, virtual_usb, 1);
    puts("diagnostic init argument regression tests passed");
    return 0;
}
