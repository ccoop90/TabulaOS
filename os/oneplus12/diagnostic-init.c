#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <signal.h>
#include <stdio.h>
#include <string.h>
#include <sys/mount.h>
#include <sys/stat.h>
#include <sys/utsname.h>
#include <termios.h>
#include <unistd.h>

static int report(FILE *output) {
    struct utsname system;
    if (uname(&system) != 0) {
        perror("diagnostic: uname");
        return 1;
    }
    if (fprintf(output, "mobile-os diagnostic init\nkernel=%s\nmachine=%s\n"
                "storage_policy=no block-device mounts or writes\n",
                system.release, system.machine) < 0 || fflush(output) != 0) {
        perror("diagnostic: write report");
        return 1;
    }
    return 0;
}

static int write_attribute(const char *path, const char *value) {
    int fd = open(path, O_WRONLY | O_CLOEXEC);
    if (fd < 0) {
        perror(path);
        return -1;
    }
    size_t length = strlen(value);
    ssize_t written = write(fd, value, length);
    if (written != (ssize_t)length) {
        if (written >= 0) {
            errno = EIO;
        }
        perror(path);
        close(fd);
        return -1;
    }
    if (close(fd) != 0) {
        perror(path);
        return -1;
    }
    return 0;
}

static int virtual_usb_report(void) {
    static const char gadget[] = "/sys/kernel/config/usb_gadget/tabula-test";
    if (signal(SIGPIPE, SIG_IGN) == SIG_ERR) {
        perror("diagnostic: configure virtual USB signal handling");
        return 1;
    }
    if (access("/sys/class/udc/dummy_udc.0", F_OK) != 0) {
        perror("diagnostic: virtual USB controller unavailable");
        return 1;
    }
    if (access("/dev/ttyGS0", F_OK) == 0) {
        fputs("diagnostic: virtual USB serial device is already in use\n", stderr);
        return 1;
    }
    if (errno != ENOENT) {
        perror("diagnostic: inspect virtual USB serial device");
        return 1;
    }
    if (mount("configfs", "/sys/kernel/config", "configfs", MS_NOSUID, NULL) != 0
        && errno != EBUSY) {
        perror("diagnostic: mount configfs");
        return 1;
    }
    if (mkdir(gadget, 0755) != 0 || chdir(gadget) != 0) {
        perror("diagnostic: create virtual USB gadget");
        return 1;
    }
    if (write_attribute("idVendor", "0x1d6b") != 0
        || write_attribute("idProduct", "0x0104") != 0
        || mkdir("strings/0x409", 0755) != 0
        || write_attribute("strings/0x409/serialnumber", "tabula-test") != 0
        || write_attribute("strings/0x409/manufacturer", "TabulaOS") != 0
        || write_attribute("strings/0x409/product", "Diagnostic virtual test") != 0
        || mkdir("configs/c.1", 0755) != 0
        || mkdir("configs/c.1/strings/0x409", 0755) != 0
        || write_attribute("configs/c.1/strings/0x409/configuration",
                           "Virtual test") != 0
        || mkdir("functions/acm.usb0", 0755) != 0
        || symlink("/sys/kernel/config/usb_gadget/tabula-test/functions/acm.usb0",
                   "configs/c.1/acm.usb0") != 0
        || write_attribute("UDC", "dummy_udc.0") != 0) {
        perror("diagnostic: configure virtual USB gadget");
        return 1;
    }
    for (;;) {
        int fd = open("/dev/ttyGS0", O_WRONLY | O_NOCTTY);
        if (fd < 0) {
            perror("diagnostic: open virtual USB serial");
            sleep(1);
            continue;
        }
        struct termios settings;
        if (tcgetattr(fd, &settings) != 0) {
            perror("diagnostic: read virtual USB serial settings");
            close(fd);
            return 1;
        }
        cfmakeraw(&settings);
        if (tcsetattr(fd, TCSANOW, &settings) != 0) {
            perror("diagnostic: set virtual USB serial settings");
            close(fd);
            return 1;
        }
        FILE *output = fdopen(fd, "w");
        if (output == NULL) {
            perror("diagnostic: open virtual USB stream");
            close(fd);
            return 1;
        }
        (void)report(output);
        if (fclose(output) != 0) {
            perror("diagnostic: close virtual USB serial");
        }
        sleep(1);
    }
}

int main(int argc, char **argv) {
    if (getpid() != 1) {
        if (argc == 2 && strcmp(argv[1], "--self-test") == 0) {
            return report(stdout);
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
    int virtual_usb = 0;
    for (int i = 1; i < argc; i++) {
        if (strcmp(argv[i], "--virtual-usb-test") == 0) {
            virtual_usb = 1;
        } else {
            fprintf(stderr, "diagnostic: ignoring kernel-provided init argument: %s\n",
                    argv[i]);
        }
    }
    if (virtual_usb) {
        if (signal(SIGCHLD, SIG_IGN) == SIG_ERR) {
            perror("diagnostic: configure child handling");
        } else {
            pid_t child = fork();
            if (child < 0) {
                perror("diagnostic: start virtual USB test");
            } else if (child == 0) {
                _exit(virtual_usb_report());
            }
        }
    }
    (void)report(stdout);
    puts("diagnostic: waiting; no Android, shell UI, USB ADB, or radio services");
    fflush(stdout);
    for (;;) {
        pause();
    }
}
