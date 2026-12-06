#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <string.h>
#include <sys/mount.h>
#include <sys/utsname.h>
#include <unistd.h>

static int report(void) {
    struct utsname system;
    if (uname(&system) != 0) {
        perror("diagnostic: uname");
        return 1;
    }
    printf("mobile-os diagnostic init\nkernel=%s\nmachine=%s\n", system.release,
           system.machine);
    puts("storage_policy=no block-device mounts or writes");
    fflush(stdout);
    return 0;
}

int main(int argc, char **argv) {
    if (getpid() != 1) {
        if (argc == 2 && strcmp(argv[1], "--self-test") == 0) {
            return report();
        }
        fputs("usage: init --self-test, or run as kernel PID 1\n", stderr);
        return 1;
    }

    const char *filesystems[] = {"devtmpfs", "proc", "sysfs"};
    const char *targets[] = {"/dev", "/proc", "/sys"};
    for (size_t i = 0; i < 3; i++) {
        if (mount(filesystems[i], targets[i], filesystems[i], MS_NOSUID, NULL) != 0
            && errno != EBUSY) {
            fprintf(stderr, "diagnostic: mount %s: %s\n", targets[i],
                    strerror(errno));
        }
    }
    int console = open("/dev/console", O_RDWR);
    if (console < 0) {
        perror("diagnostic: open console");
    } else {
        for (int fd = 0; fd <= 2; fd++) {
            if (dup2(console, fd) < 0) {
                perror("diagnostic: connect console");
            }
        }
        if (console > 2) {
            close(console);
        }
    }
    for (int i = 1; i < argc; i++) {
        fprintf(stderr, "diagnostic: ignoring kernel-provided init argument: %s\n",
                argv[i]);
    }
    (void)report();
    puts("diagnostic: waiting; no Android, shell UI, USB ADB, or radio services");
    fflush(stdout);
    for (;;) {
        pause();
    }
}
