#define _GNU_SOURCE
#include <assert.h>
#include <setjmp.h>

#define getpid test_getpid
#define mount test_mount
#define open test_open
#define pause test_pause
#define main diagnostic_main
#include "../os/oneplus12/diagnostic-init.c"
#undef main
#undef pause
#undef open
#undef mount
#undef getpid

static pid_t simulated_pid = 123;
static jmp_buf waiting;
static int mount_calls;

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

int test_pause(void) {
    longjmp(waiting, 1);
}

static void expect_pid1_wait(int argc, char **argv) {
    simulated_pid = 1;
    mount_calls = 0;
    if (setjmp(waiting) == 0) {
        (void)diagnostic_main(argc, argv);
        assert(!"PID 1 must not exit");
    }
    assert(mount_calls == 3);
}

int main(void) {
    char *plain[] = {"init", NULL};
    char *forwarded[] = {"init", "nokaslr", "bootloader-option", NULL};
    char *self_test[] = {"init", "--self-test", NULL};
    assert(diagnostic_main(1, plain) == 1);
    assert(diagnostic_main(3, forwarded) == 1);
    assert(diagnostic_main(2, self_test) == 0);
    expect_pid1_wait(3, forwarded);
    expect_pid1_wait(2, self_test);
    puts("diagnostic init argument regression tests passed");
    return 0;
}
