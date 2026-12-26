#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <linux/loop.h>
#include <stdarg.h>
#include <stdbool.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/ioctl.h>
#include <sys/mount.h>
#include <sys/stat.h>
#include <sys/sysmacros.h>
#include <sys/syscall.h>
#include <sys/utsname.h>
#include <sys/wait.h>
#include <unistd.h>

#define ARRAY_SIZE(items) (sizeof(items) / sizeof((items)[0]))
#define RAW_LOG_OFFSET (32137216ULL * 512ULL)
#define RAW_KMSG_OFFSET (RAW_LOG_OFFSET + 100ULL * 4096ULL)

static const char *modules[] = {
    "qcom-cpufreq-hw.ko",
    "sched-walt.ko",
    "debug-regulator.ko",
    "proxy-consumer.ko",
    "gh_dbl.ko",
    "gh_msgq.ko",
    "gh_arm_drv.ko",
    "gh_rm_drv.ko",
    "gh_mem_notifier.ko",
    "qcom_hwspinlock.ko",
    "smem.ko",
    "qcom-scm.ko",
    "pinctrl-msm.ko",
    "pinctrl-pineapple.ko",
    "secure_buffer.ko",
    "msm_dma_iommu_mapping.ko",
    "mem_buf_dev.ko",
    "qcom_dma_heaps.ko",
    "debug_symbol.ko",
    "minidump.ko",
    "qcom_ipc_logging.ko",
    "crm.ko",
    "gdsc-regulator.ko",
    "clk-qcom.ko",
    "socinfo.ko",
    "buildvariant.ko",
    "oplusboot.ko",
    "oplus_bsp_boot_projectinfo.ko",
    "device_info.ko",
    "tmecom-intf.ko",
    "hwkm.ko",
    "crypto-qti.ko",
    "ufshcd-crypto-qti.ko",
    "phy-qcom-ufs.ko",
    "phy-qcom-ufs-qmp-v4-pineapple.ko",
    "ufs_qcom.ko",
};

static void console_report(const char *format, ...) {
    va_list args;
    va_start(args, format);
    vfprintf(stderr, format, args);
    fputc('\n', stderr);
    va_end(args);
}

static void dump_file_to_raw(const char *path, off_t offset, size_t limit) {
    int input = open(path, O_RDONLY | O_NONBLOCK | O_CLOEXEC);
    int output = open("/dev/sda13", O_WRONLY | O_CLOEXEC);
    if (input < 0 || output < 0) {
        if (input >= 0) {
            close(input);
        }
        if (output >= 0) {
            close(output);
        }
        return;
    }
    char buffer[4096];
    size_t written = 0;
    while (written < limit) {
        ssize_t length = read(input, buffer, sizeof(buffer));
        if (length == 0 || (length < 0 && errno == EAGAIN)) {
            break;
        }
        if (length < 0) {
            continue;
        }
        size_t amount = (size_t)length;
        if (amount > limit - written) {
            amount = limit - written;
        }
        ssize_t stored = pwrite(output, buffer, amount, offset + written);
        if (stored <= 0) {
            break;
        }
        written += (size_t)stored;
    }
    fsync(output);
    close(input);
    close(output);
}

static void dump_kernel_tail_to_raw(off_t offset, size_t limit) {
    char *buffer = malloc(limit);
    int output = open("/dev/sda13", O_WRONLY | O_CLOEXEC);
    if (buffer == NULL || output < 0) {
        free(buffer);
        if (output >= 0) {
            close(output);
        }
        return;
    }
    int length = syscall(SYS_syslog, 3, buffer, (int)limit);
    if (length > 0) {
        if (pwrite(output, buffer, (size_t)length, offset) != length) {
            console_report("tabula-init: short kernel log write");
        }
        fsync(output);
    }
    close(output);
    free(buffer);
}

static int wait_for_drm_device(int attempts) {
    for (int attempt = 0; attempt < attempts; attempt++) {
        if (access("/dev/dri/card0", F_OK) == 0) {
            return 0;
        }
        if (attempt == 5) {
            dump_kernel_tail_to_raw(
                RAW_LOG_OFFSET + 180ULL * 4096ULL, 240 * 1024);
        }
        sleep(1);
    }
    return -1;
}

static void write_raw_stage(const char *message);

static int mkdir_if_missing(const char *path) {
    return mkdir(path, 0755) == 0 || errno == EEXIST ? 0 : -1;
}

static void write_text(const char *path, const char *text) {
    int fd = open(path, O_WRONLY | O_CLOEXEC);
    if (fd < 0) {
        console_report("tabula-init: open %s: %s", path, strerror(errno));
        return;
    }
    if (write(fd, text, strlen(text)) != (ssize_t)strlen(text)) {
        console_report("tabula-init: write %s: %s", path, strerror(errno));
    }
    close(fd);
}

static void abort_optional_display_firmware(void) {
    if (fork() != 0) {
        return;
    }
    static const char *paths[] = {
        "/sys/class/firmware/dsi_prop/loading",
        "/sys/class/firmware/dsi_prop_sec/loading",
    };
    bool aborted[ARRAY_SIZE(paths)] = {false};
    for (int attempt = 0; attempt < 1200; attempt++) {
        for (size_t index = 0; index < ARRAY_SIZE(paths); index++) {
            if (!aborted[index] && access(paths[index], F_OK) == 0) {
                write_text(paths[index], "-1\n");
                aborted[index] = true;
            }
        }
        if (aborted[0] && aborted[1]) {
            _exit(0);
        }
        usleep(10000);
    }
    _exit(0);
}

static int mount_tree(const char *source, const char *target, const char *type) {
    if (mount(source, target, type, 0, NULL) == 0 || errno == EBUSY) {
        return 0;
    }
    console_report("tabula-init: mount %s on %s: %s", type, target, strerror(errno));
    return -1;
}

static void write_stage(const char *root, const char *message) {
    char path[128];
    snprintf(path, sizeof(path), "%s/var/log/tabula-native-boot.log", root);
    int fd = open(path, O_WRONLY | O_CREAT | O_APPEND | O_CLOEXEC, 0644);
    if (fd < 0) {
        return;
    }
    dprintf(fd, "%s\n", message);
    close(fd);
}

static void write_raw_stage(const char *message) {
    int fd = open("/dev/sda13", O_RDWR | O_CLOEXEC);
    if (fd < 0) {
        return;
    }
    char record[4096] = "TABULA-NATIVE-DIAGNOSTIC\n";
    size_t prefix = strlen(record);
    if (prefix < sizeof(record)) {
        snprintf(record + prefix, sizeof(record) - prefix, "%s\n", message);
    }
    const char *suffix = "stage";
    if (strcmp(message, "module loading started") == 0) {
        suffix = "00-module-start";
    } else if (strstr(message, "UFS ready") != NULL) {
        suffix = "10-ufs-ready";
    } else if (strstr(message, "attaching") != NULL) {
        suffix = "11-loop-setup";
    } else if (strstr(message, "loop ready") != NULL) {
        suffix = "12-loop-ready";
    } else if (strstr(message, "DRM device ready") != NULL) {
        suffix = "13-drm-ready";
    } else if (strstr(message, "ext4 root mounted") != NULL) {
        suffix = "20-root-mounted";
    } else if (strstr(message, "switch") != NULL) {
        suffix = "30-switch-root";
    } else if (strstr(message, "pid1") != NULL) {
        suffix = "40-pid1";
    } else if (strstr(message, "exec") != NULL) {
        suffix = "35-exec";
    } else if (strstr(message, "timed out waiting for DRM") != NULL) {
        suffix = "14-drm-timeout";
    } else if (strstr(message, "DRM open probe") != NULL) {
        suffix = "15-drm-open";
    } else if (strstr(message, "brightness status") != NULL) {
        suffix = "16-brightness";
    } else if (strstr(message, "modetest status") != NULL) {
        suffix = "17-modetest";
    }
    if (pwrite(fd, record, sizeof(record),
               RAW_LOG_OFFSET + (off_t)atoi(suffix) * 4096) != (ssize_t)sizeof(record)) {
        console_report("tabula-init: write raw diagnostic: %s", strerror(errno));
    }
    fsync(fd);
    close(fd);
}

static int command_line_has(const char *needle) {
    int fd = open("/proc/cmdline", O_RDONLY | O_CLOEXEC);
    if (fd < 0) {
        return 0;
    }
    char command[4096];
    ssize_t length = read(fd, command, sizeof(command) - 1);
    close(fd);
    if (length <= 0) {
        return 0;
    }
    command[length] = 0;
    return strstr(command, needle) != NULL;
}

static int load_module(const char *name) {
    char path[256];
    if (strlen(name) > sizeof(path) - sizeof("/lib/modules/")) {
        console_report("tabula-init: module name is too long: %s", name);
        return -1;
    }
    snprintf(path, sizeof(path), "/lib/modules/%s", name);
    int fd = open(path, O_RDONLY | O_CLOEXEC);
    if (fd < 0) {
        console_report("tabula-init: missing module %s: %s", name, strerror(errno));
        return -1;
    }
    if (syscall(SYS_finit_module, fd, "", 0) != 0) {
        int error = errno;
        close(fd);
        if (error == EEXIST) {
            return 0;
        }
        console_report("tabula-init: load module %s: %s", name, strerror(error));
        return 1;
    }
    close(fd);
    return 0;
}

static int load_modules(void) {
    char names[512][128];
    unsigned char loaded[512] = {0};
    size_t count = 0;
    FILE *list = fopen("/lib/modules/modules.load.recovery", "r");
    if (list == NULL) {
        list = fopen("/lib/modules/modules.load", "r");
    }
    if (list != NULL) {
        char line[124];
        while (count < ARRAY_SIZE(names)
            && fgets(line, sizeof(line), list) != NULL) {
            line[strcspn(line, "\r\n")] = 0;
            if (line[0] == 0 || line[0] == '#') {
                continue;
            }
            if (strlen(line) > sizeof(names[0]) - 4) {
                console_report("tabula-init: module list entry is too long");
                fclose(list);
                return -1;
            }
            if (strstr(line, ".ko") == NULL) {
                snprintf(names[count], sizeof(names[count]), "%s.ko", line);
            } else {
                snprintf(names[count], sizeof(names[count]), "%s", line);
            }
            count++;
        }
        fclose(list);
    }
    if (count == 0) {
        for (size_t i = 0; i < ARRAY_SIZE(modules); i++) {
            snprintf(names[count++], sizeof(names[0]), "%s", modules[i]);
        }
        console_report("tabula-init: vendor module list missing; using embedded fallback");
    } else {
        console_report("tabula-init: loading %zu vendor recovery modules", count);
    }
    if (count < ARRAY_SIZE(names)
        && access("/lib/modules/tabula-display-compat.ko", F_OK) == 0) {
        snprintf(names[count], sizeof(names[0]), "tabula-display-compat.ko");
        count++;
    }
    size_t remaining = count;
    while (remaining > 0) {
        size_t progress = 0;
        for (size_t i = 0; i < count; i++) {
            if (loaded[i]) {
                continue;
            }
            int result = load_module(names[i]);
            if (result < 0) {
                return -1;
            }
            if (result == 0) {
                loaded[i] = 1;
                remaining--;
                progress++;
            }
        }
        if (progress == 0) {
            console_report("tabula-init: module dependencies remain unresolved");
            for (size_t i = 0; i < count; i++) {
                if (!loaded[i]) {
                    console_report("tabula-init: unresolved module: %s", names[i]);
                }
            }
            return 1;
        }
    }
    return 0;
}

static int wait_for(const char *path, int attempts) {
    for (int attempt = 0; attempt < attempts; attempt++) {
        if (access(path, F_OK) == 0) {
            return 0;
        }
        sleep(1);
    }
    console_report("tabula-init: timed out waiting for %s", path);
    return -1;
}

static int configure_loop(const char *backing, const char **loop_path) {
    int control = open("/dev/loop-control", O_RDWR | O_CLOEXEC);
    if (control < 0) {
        console_report("tabula-init: open loop-control: %s", strerror(errno));
        return -1;
    }
    int number = ioctl(control, LOOP_CTL_GET_FREE);
    close(control);
    if (number < 0) {
        console_report("tabula-init: allocate loop: %s", strerror(errno));
        return -1;
    }
    static char path[32];
    snprintf(path, sizeof(path), "/dev/loop%d", number);
    if (access(path, F_OK) != 0 && mknod(path, S_IFBLK | 0600, makedev(7, number)) != 0) {
        console_report("tabula-init: create %s: %s", path, strerror(errno));
        return -1;
    }
    int loop = open(path, O_RDWR | O_CLOEXEC);
    int file = open(backing, O_RDWR | O_CLOEXEC);
    if (loop < 0 || file < 0) {
        console_report("tabula-init: open loop backing: %s", strerror(errno));
        return -1;
    }
    if (ioctl(loop, LOOP_SET_FD, file) != 0) {
        console_report("tabula-init: attach loop backing: %s", strerror(errno));
        return -1;
    }
    struct loop_info64 info;
    memset(&info, 0, sizeof(info));
    info.lo_offset = 15360000ULL * 512ULL;
    info.lo_sizelimit = 8ULL * 1024ULL * 1024ULL * 1024ULL;
    snprintf((char *)info.lo_file_name, sizeof(info.lo_file_name), "tabulaos-super-tail");
    if (ioctl(loop, LOOP_SET_STATUS64, &info) != 0) {
        console_report("tabula-init: configure loop: %s", strerror(errno));
        return -1;
    }
    close(file);
    close(loop);
    *loop_path = path;
    return 0;
}

static int prepare_console(void) {
    mkdir_if_missing("/dev");
    if (mount_tree("devtmpfs", "/dev", "devtmpfs") != 0) {
        return -1;
    }
    int console = open("/dev/console", O_RDWR | O_CLOEXEC);
    if (console < 0) {
        return 0;
    }
    for (int fd = 0; fd <= 2; fd++) {
        dup2(console, fd);
    }
    if (console > 2) {
        close(console);
    }
    return 0;
}

int main(void) {
    if (getpid() != 1) {
        fputs("tabula-init must run as PID 1\n", stderr);
        return 1;
    }
    mkdir_if_missing("/proc");
    mkdir_if_missing("/sys");
    mkdir_if_missing("/newroot");
    if (prepare_console() != 0
        || mount_tree("proc", "/proc", "proc") != 0
        || mount_tree("sysfs", "/sys", "sysfs") != 0) {
        return 1;
    }
    console_report("tabula-init: early native boot on %s", "OnePlus 12");
    int qemu = command_line_has("tabula.qemu=1");
    const char *root_device = "/dev/vda";
    if (!qemu) {
        write_text("/sys/class/firmware/timeout", "1\n");
        abort_optional_display_firmware();
        write_raw_stage("module loading started");
        load_modules();
        if (wait_for("/dev/sda13", 30) != 0) {
            return 1;
        }
        if (wait_for_drm_device(20) != 0) {
            write_raw_stage("timed out waiting for DRM device");
            dump_file_to_raw("/proc/modules", RAW_KMSG_OFFSET, 16 * 4096);
            dump_kernel_tail_to_raw(
                RAW_KMSG_OFFSET + 16 * 4096, 240 * 1024);
            return 1;
        }
        write_raw_stage("DRM device ready");
        dump_kernel_tail_to_raw(
            RAW_LOG_OFFSET + 180ULL * 4096ULL, 240 * 1024);
        write_raw_stage("UFS ready; attaching reserved TabulaOS root");
        if (configure_loop("/dev/sda13", &root_device) != 0) {
            write_raw_stage("loop setup failed");
            return 1;
        }
        write_raw_stage("loop ready; mounting ext4 root");
    } else {
        for (int attempt = 0; attempt < 30; attempt++) {
            if (access("/dev/vda", F_OK) == 0) {
                root_device = "/dev/vda";
                break;
            }
            if (access("/dev/nvme0n1", F_OK) == 0) {
                root_device = "/dev/nvme0n1";
                break;
            }
            sleep(1);
        }
        if (access(root_device, F_OK) != 0
            && access("/dev/nvme0n1", F_OK) != 0) {
            console_report("tabula-init: timed out waiting for a QEMU block device");
            return 1;
        }
    }
    console_report("tabula-init: mounting %s as the TabulaOS root", root_device);
    if (mount(root_device, "/newroot", "ext4", 0, "errors=panic") != 0) {
        console_report("tabula-init: mount root: %s", strerror(errno));
        if (!qemu) {
            write_raw_stage("ext4 mount failed");
        }
        return 1;
    }
    if (!qemu) {
        write_raw_stage("ext4 root mounted");
    }
    mkdir_if_missing("/newroot/var");
    mkdir_if_missing("/newroot/var/log");
    write_stage("/newroot", "native root mounted; moving virtual filesystems");
    const char *trees[] = {"/dev", "/proc", "/sys"};
    for (size_t index = 0; index < ARRAY_SIZE(trees); index++) {
        const char *tree = trees[index];
        char target[64];
        snprintf(target, sizeof(target), "/newroot%s", tree);
        mkdir_if_missing(target);
        if (mount(tree, target, NULL, MS_MOVE, NULL) != 0) {
            console_report("tabula-init: move %s: %s", tree, strerror(errno));
            return 1;
        }
    }
    if (chdir("/newroot") != 0
        || mount(".", "/", NULL, MS_MOVE, NULL) != 0
        || chroot(".") != 0
        || chdir("/") != 0) {
        console_report("tabula-init: switch root: %s", strerror(errno));
        return 1;
    }
    if (!qemu) {
        write_raw_stage("switch root complete; executing systemd");
    }
    write_stage("", "switch root complete; executing systemd");
    if (!qemu) {
        mkdir_if_missing("/run");
        mkdir_if_missing("/run/user");
        mkdir_if_missing("/run/user/1000");
        if (chown("/run/user/1000", 1000, 1000) != 0
            || chmod("/run/user/1000", 0700) != 0) {
            console_report("tabula-init: runtime directory: %s", strerror(errno));
            return 1;
        }
        if (chown("/dev/dri/card0", 0, 44) != 0
            || chmod("/dev/dri/card0", 0666) != 0) {
            console_report("tabula-init: DRM permissions: %s", strerror(errno));
            return 1;
        }
        int drm = open("/dev/dri/card0", O_RDWR | O_CLOEXEC);
        if (drm < 0) {
            console_report("tabula-init: DRM open probe: %s", strerror(errno));
            write_raw_stage("DRM open probe failed");
            return 1;
        }
        close(drm);
        write_raw_stage("DRM open probe passed");
        if (access("/dev/dri/renderD128", F_OK) == 0
            && (chown("/dev/dri/renderD128", 0, 994) != 0
                || chmod("/dev/dri/renderD128", 0660) != 0)) {
            console_report("tabula-init: render permissions: %s", strerror(errno));
            return 1;
        }
        mkdir_if_missing("/tmp/.X11-unix");
        if (chmod("/tmp/.X11-unix", 01777) != 0) {
            console_report("tabula-init: X11 socket directory: %s", strerror(errno));
            return 1;
        }
        setenv("HOME", "/home/mobile", 1);
        setenv("USER", "mobile", 1);
        setenv("LOGNAME", "mobile", 1);
        setenv("XDG_RUNTIME_DIR", "/run/user/1000", 1);
        setenv("XDG_SESSION_TYPE", "x11", 1);
        setenv("MOBILE_OS_RENDERER", "auto", 1);
        setenv("MOBILE_OS_NATIVE_APP_HOST",
               "/usr/local/lib/mobile-os-shell/runtime/native-app-host.py", 1);
        pid_t modetest = fork();
        if (modetest == 0) {
            int log = open("/var/log/modetest.log",
                           O_WRONLY | O_CREAT | O_TRUNC | O_CLOEXEC, 0644);
            if (log >= 0) {
                dup2(log, STDOUT_FILENO);
                dup2(log, STDERR_FILENO);
                close(log);
            }
            execl("/usr/bin/modetest", "modetest", "-c", NULL);
            _exit(127);
        }
        if (modetest > 0) {
            int status;
            waitpid(modetest, &status, 0);
            char message[256];
            snprintf(message, sizeof(message), "modetest status: %d", status);
            write_raw_stage(message);
        }
        pid_t brightness = fork();
        if (brightness == 0) {
            int log = open("/var/log/modetest.log",
                           O_WRONLY | O_CREAT | O_APPEND | O_CLOEXEC, 0644);
            if (log >= 0) {
                dup2(log, STDOUT_FILENO);
                dup2(log, STDERR_FILENO);
                close(log);
            }
            execl("/usr/bin/modetest", "modetest", "-w", "69:brightness:65535", NULL);
            _exit(127);
        }
        if (brightness > 0) {
            int status;
            waitpid(brightness, &status, 0);
            char message[256];
            snprintf(message, sizeof(message), "brightness status: %d", status);
            write_raw_stage(message);
        }
        if (access("/usr/bin/xinit", X_OK) != 0
            || access("/usr/local/lib/mobile-os-shell/mobile-os-session.sh", X_OK) != 0) {
            write_raw_stage("direct kiosk prerequisite missing");
            return 1;
        }
        write_raw_stage("exec direct kiosk");
        int xinit_log = open("/var/log/direct-xinit.log",
                             O_WRONLY | O_CREAT | O_APPEND | O_CLOEXEC, 0644);
        if (xinit_log >= 0) {
            dup2(xinit_log, STDOUT_FILENO);
            dup2(xinit_log, STDERR_FILENO);
            close(xinit_log);
        }
        execl("/usr/bin/xinit", "xinit",
              "/usr/local/lib/mobile-os-shell/mobile-os-session.sh",
              "--", ":0", "-nolisten", "tcp", "-s", "0", "-dpms", NULL);
        char message[256];
        snprintf(message, sizeof(message), "direct kiosk exec failed: %s", strerror(errno));
        write_raw_stage(message);
    } else {
        execl("/sbin/init", "init", NULL);
    }
    console_report("tabula-init: execute userspace: %s", strerror(errno));
    return 1;
}
