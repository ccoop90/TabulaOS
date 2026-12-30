/*
 * PID 1 for the native OnePlus 12 boot.
 *
 * A request on disk selects a timed trial or the persistent boot. Only the latter
 * confirms the slot after Home appears. Without a request the phone restarts: a
 * slot that was never confirmed exhausts the bootloader's attempts and returns to
 * Android, and any other stops in the bootloader after as many starts.
 */
#define _GNU_SOURCE
#include <ctype.h>
#include <dirent.h>
#include <errno.h>
#include <fcntl.h>
#include <ftw.h>
#include <linux/input.h>
#include <linux/loop.h>
#include <linux/magic.h>
#include <linux/reboot.h>
#include <net/if.h>
#include <signal.h>
#include <stdarg.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/ioctl.h>
#include <sys/mman.h>
#include <sys/mount.h>
#include <sys/reboot.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/syscall.h>
#include <sys/sysmacros.h>
#include <sys/vfs.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

#define ARRAY_SIZE(items) (sizeof(items) / sizeof((items)[0]))
#define STORAGE_NAME "super"
#define ROOT_OFFSET (15360000ULL * 512ULL)
#define ROOT_SIZE (8ULL * 1024ULL * 1024ULL * 1024ULL)
#define RUNTIME "/usr/local/lib/mobile-os-shell"
#define DEFAULT_SESSION_SECONDS 300
/* The bootloader gives a slot that was never confirmed as many attempts. */
#define UNARMED_STARTS 7
/* A desktop that ends sooner after Home appeared counts as a failed start. */
#define SETTLED_SECONDS 120
/* A full check took 0.2 to 3 seconds on a PC. */
#define CHECK_SECONDS 60
#ifndef BRIGHTNESS
#define BRIGHTNESS "/sys/class/backlight/panel0-backlight/brightness"
#endif
/* Courier and the clock create these: the first when a call comes in or an alarm rings, the
 * other when nobody answered it. */
#ifndef ALERT_WAKE
#define ALERT_WAKE "/run/user/1000/tabula-wake-"
#define ALERT_REST "/run/user/1000/tabula-rest-"
#endif
/* The shell (src/power.rs) creates this before it ends to have the phone switched off. */
#define POWER_OFF "/run/user/1000/tabula-power-off"
/* mobile-os-session.sh creates this if the shell ended by itself and not with an error. */
#define SHELL_ENDED "/run/user/1000/tabula-shell-ended"

/*
 * Diagnostic records are 4 KiB blocks directly after the root filesystem, so
 * Android can read them even if that filesystem never mounted.
 */
#define RECORD_SIZE 4096
#define RECORD_BASE (32137216ULL * 512ULL)
#define KERNEL_LOG_SIZE (60 * RECORD_SIZE)
enum record {
    RECORD_BOOT = 1,
    RECORD_MODULES = 2,
    RECORD_RETURNS = 3,
    RECORD_STORAGE = 10,
    RECORD_DISPLAY_DRIVER = 13,
    RECORD_SPLASH = 17,
    RECORD_ROOT = 20,
    RECORD_CHECK = 25,
    RECORD_SWITCH_ROOT = 30,
    RECORD_SESSION = 35,
    RECORD_SESSION_END = 40,
    RECORD_TOUCHES = 41,
    RECORD_FINISHED = 45,
    RECORD_KERNEL_LOG = 180,
};

struct module {
    char name[128];
    bool loaded;
};

static const char *const storage_modules[] = {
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

static struct module modules[512];
static size_t module_count;
static char *dependencies;
static char command_line[8192];
static char storage[280];
static bool root_ready;
static bool primary;
static bool to_bootloader;
static bool switch_off;
static volatile double *deadline;
static int sysrq = -1;

static void console_report(const char *format, ...) {
    va_list args;
    va_start(args, format);
    vfprintf(stderr, format, args);
    fputc('\n', stderr);
    va_end(args);
}

static double uptime(void) {
    struct timespec now;
    clock_gettime(CLOCK_MONOTONIC, &now);
    return now.tv_sec + now.tv_nsec / 1e9;
}

static bool write_raw(int number, const void *data, size_t size) {
    int fd = open(storage, O_WRONLY | O_CLOEXEC);
    if (fd < 0) {
        return false;
    }
    bool stored = pwrite(fd, data, size, RECORD_BASE + number * RECORD_SIZE)
                      == (ssize_t)size
                  && fsync(fd) == 0;
    close(fd);
    return stored;
}

static bool save_returns(unsigned int returns) {
    char block[RECORD_SIZE] = {0};
    snprintf(block, sizeof(block), "%u\n", returns);
    return write_raw(RECORD_RETURNS, block, sizeof(block));
}

static void append_text(const char *path, const char *text) {
    int fd = open(path, O_WRONLY | O_CREAT | O_APPEND | O_CLOEXEC, 0644);
    if (fd >= 0) {
        dprintf(fd, "%s\n", text);
        close(fd);
    }
}

static void record(int number, const char *format, ...) {
    static const char header[] = "TABULA-NATIVE-DIAGNOSTIC\n";
    char block[RECORD_SIZE] = {0};
    int used = snprintf(block, sizeof(block), "%s[%.1f] ", header, uptime());
    va_list args;
    va_start(args, format);
    vsnprintf(block + used, sizeof(block) - used, format, args);
    va_end(args);
    const char *message = block + strlen(header);
    console_report("tabula-init: %s", message);
    write_raw(number, block, sizeof(block));
    if (root_ready) {
        append_text("/var/log/tabula-native-boot.log", message);
    }
}

static void save_kernel_log(void) {
    static char log[256 * 1024];
    int length = syscall(SYS_syslog, 3, log, (int)sizeof(log));
    if (length <= 0) {
        return;
    }
    int start = length > KERNEL_LOG_SIZE ? length - KERNEL_LOG_SIZE : 0;
    write_raw(RECORD_KERNEL_LOG, log + start, length - start);
}

/*
 * Copies the whole kernel log to disk. Without its helper processor the charger
 * driver repeats the same errors several times a second, which would push
 * everything else out of the kernel's own buffer.
 */
static void follow_kernel_log(void) {
    if (fork() != 0) {
        return;
    }
    static char line[8192];
    int input = open("/dev/kmsg", O_RDONLY | O_CLOEXEC);
    FILE *output = fopen("/var/log/tabula-kernel.log", "we");
    if (input < 0 || output == NULL) {
        _exit(1);
    }
    for (;;) {
        ssize_t length = read(input, line, sizeof(line) - 1);
        if (length <= 0) {
            if (length < 0 && (errno == EPIPE || errno == EINTR)) {
                continue;
            }
            _exit(0);
        }
        line[length] = 0;
        unsigned long long microseconds = 0;
        char *text = strchr(line, ';');
        if (text == NULL || strstr(text, "OPLUS_CHG[VIRTUAL_BUCK]") != NULL
            || strstr(text, "OPLUS_CHG[MMS_GAUGE]") != NULL) {
            continue;
        }
        sscanf(line, "%*u,%*u,%llu", &microseconds);
        text[strcspn(text, "\n")] = 0;
        fprintf(output, "[%5llu.%06llu] %s\n", microseconds / 1000000,
                microseconds % 1000000, text + 1);
        fflush(output);
        if (primary && ftell(output) >= 8 * 1024 * 1024) {
            _exit(0);
        }
    }
}

static void allow_seconds(double seconds) {
    if (deadline != NULL) {
        *deadline = uptime() + seconds;
    }
}

/*
 * Restarts the phone if a step never returns. Without this, a hung driver call
 * leaves a black screen that only a forced power-off can clear.
 */
static void start_guard(double seconds) {
    if (deadline == NULL) {
        void *shared = mmap(NULL, sizeof(*deadline), PROT_READ | PROT_WRITE,
                            MAP_SHARED | MAP_ANONYMOUS, -1, 0);
        if (shared == MAP_FAILED) {
            return;
        }
        deadline = shared;
        sysrq = open("/proc/sysrq-trigger", O_WRONLY | O_CLOEXEC);
    }
    allow_seconds(seconds);
    if (fork() != 0) {
        return;
    }
    while (uptime() < *deadline) {
        usleep(200000);
    }
    if (fork() == 0) {
        sync();
        reboot(RB_AUTOBOOT);
        _exit(1);
    }
    sleep(12);
    if (write(sysrq, "b", 1) != 1) {
        reboot(RB_AUTOBOOT);
    }
    for (;;) {
        pause();
    }
}

static void stop_processes(int signal, double seconds) {
    double end = uptime() + seconds;
    pid_t pid;
    kill(-1, signal);
    while ((pid = waitpid(-1, NULL, WNOHANG)) >= 0 && uptime() < end) {
        if (pid == 0) {
            usleep(20000);
        }
    }
}

__attribute__((noreturn)) static void restart_now(void) {
    stop_processes(SIGTERM, 2);
    stop_processes(SIGKILL, 1);
    start_guard(15);
    sync();
    mount(NULL, "/", NULL, MS_REMOUNT | MS_RDONLY, NULL);
    sync();
    if (to_bootloader) {
        save_returns(0);
        syscall(SYS_reboot, LINUX_REBOOT_MAGIC1, LINUX_REBOOT_MAGIC2,
                LINUX_REBOOT_CMD_RESTART2, "bootloader");
        console_report("tabula-init: reboot to bootloader: %s", strerror(errno));
    }
    if (switch_off) {
        reboot(RB_POWER_OFF);
        console_report("tabula-init: switch off: %s", strerror(errno));
    }
    reboot(RB_AUTOBOOT);
    for (;;) {
        pause();
    }
}

__attribute__((noreturn)) static void finish(const char *reason) {
    allow_seconds(40);
    record(RECORD_FINISHED, "%s: %s", switch_off ? "switching off" : "restarting", reason);
    if (!root_ready) {
        save_kernel_log();
    }
    restart_now();
}

static int mkdir_if_missing(const char *path) {
    return mkdir(path, 0755) == 0 || errno == EEXIST ? 0 : -1;
}

static bool write_text(const char *path, const char *text) {
    int fd = open(path, O_WRONLY | O_CLOEXEC);
    if (fd < 0) {
        console_report("tabula-init: open %s: %s", path, strerror(errno));
        return false;
    }
    bool written = write(fd, text, strlen(text)) == (ssize_t)strlen(text);
    if (!written) {
        console_report("tabula-init: write %s: %s", path, strerror(errno));
    }
    close(fd);
    return written;
}

static size_t read_text(const char *path, char *text, size_t size) {
    size_t used = 0;
    int fd = open(path, O_RDONLY | O_CLOEXEC);
    if (fd >= 0) {
        ssize_t length;
        while (used + 1 < size
               && (length = read(fd, text + used, size - used - 1)) > 0) {
            used += (size_t)length;
        }
        close(fd);
    }
    text[used] = 0;
    return used;
}

static void read_line(const char *path, char *text, size_t size) {
    read_text(path, text, size);
    text[strcspn(text, "\n")] = 0;
}

static int mount_tree(const char *source, const char *target, const char *type,
                      const char *options) {
    if (mount(source, target, type, 0, options) == 0 || errno == EBUSY) {
        return 0;
    }
    console_report("tabula-init: mount %s on %s: %s", type, target, strerror(errno));
    return -1;
}

static bool wait_for(const char *path, int seconds) {
    double end = uptime() + seconds;
    while (access(path, F_OK) != 0) {
        if (uptime() > end) {
            return false;
        }
        usleep(50000);
    }
    return true;
}

/* The disks are numbered in a different order on some starts, so go by name. */
static bool find_storage(int seconds) {
    double end = uptime() + seconds;
    do {
        DIR *blocks = opendir("/sys/class/block");
        struct dirent *block;
        while (blocks != NULL && (block = readdir(blocks)) != NULL) {
            char path[300], details[512];
            snprintf(path, sizeof(path), "/sys/class/block/%s/uevent", block->d_name);
            read_text(path, details, sizeof(details));
            if (strstr(details, "\nPARTNAME=" STORAGE_NAME "\n") != NULL) {
                snprintf(storage, sizeof(storage), "/dev/%s", block->d_name);
                break;
            }
        }
        if (blocks != NULL) {
            closedir(blocks);
        }
        if (storage[0] != 0 && access(storage, F_OK) == 0) {
            return true;
        }
        usleep(50000);
    } while (uptime() < end);
    return false;
}

/* Finds "key=value" in space-separated text. */
static bool find_option(const char *text, const char *key, char *value, size_t size) {
    size_t key_length = strlen(key);
    while (*text != 0) {
        size_t length = strcspn(text, " \t\r\n");
        if (length > key_length && text[key_length] == '='
            && strncmp(text, key, key_length) == 0) {
            snprintf(value, size, "%.*s", (int)(length - key_length - 1),
                     text + key_length + 1);
            return true;
        }
        text += length;
        text += strspn(text, " \t\r\n");
    }
    return false;
}

/* The kernel treats '-' and '_' in module names as the same character. */
static bool same_module(const char *left, const char *right, size_t length) {
    for (size_t index = 0; index < length; index++) {
        char a = left[index] == '-' ? '_' : left[index];
        char b = right[index] == '-' ? '_' : right[index];
        if (a != b || a == 0) {
            return false;
        }
    }
    return true;
}

/*
 * Collects "module.option=value" entries from the kernel command line. The
 * kernel only applies those to built-in code; for loadable modules it is up to
 * userspace. The bootloader passes the display and touch panel this way.
 */
static void module_options(const char *name, const char *command, char *options,
                           size_t size) {
    size_t name_length = strlen(name);
    size_t used = 0;
    if (name_length > 3 && strcmp(name + name_length - 3, ".ko") == 0) {
        name_length -= 3;
    }
    options[0] = 0;
    while (*command != 0) {
        bool quoted = false;
        size_t length = 0;
        while (command[length] != 0
               && (quoted || !isspace((unsigned char)command[length]))) {
            quoted ^= command[length] == '"';
            length++;
        }
        const char *option = command + name_length + 1;
        if (length > name_length + 1 && command[name_length] == '.'
            && same_module(command, name, name_length)
            && memchr(option, '=', length - name_length - 1) != NULL) {
            size_t option_length = length - name_length - 1;
            if (used + option_length + 2 <= size) {
                if (used > 0) {
                    options[used++] = ' ';
                }
                memcpy(options + used, option, option_length);
                used += option_length;
                options[used] = 0;
            }
        }
        command += length;
        while (isspace((unsigned char)*command)) {
            command++;
        }
    }
}

static struct module *find_module(const char *name, size_t length) {
    for (size_t index = 0; index < module_count; index++) {
        if (strlen(modules[index].name) == length
            && same_module(modules[index].name, name, length)) {
            return &modules[index];
        }
    }
    return NULL;
}

static void add_module(const char *name) {
    if (module_count < ARRAY_SIZE(modules)
        && strlen(name) + 4 <= sizeof(modules[0].name)) {
        snprintf(modules[module_count++].name, sizeof(modules[0].name), "%s%s",
                 name, strstr(name, ".ko") == NULL ? ".ko" : "");
    }
}

static void list_modules(void) {
    static char dependency_text[512 * 1024];
    read_text("/lib/modules/modules.dep", dependency_text, sizeof(dependency_text));
    dependencies = dependency_text;
    FILE *list = fopen("/lib/modules/modules.load.recovery", "r");
    if (list == NULL) {
        list = fopen("/lib/modules/modules.load", "r");
    }
    char line[256];
    while (list != NULL && fgets(line, sizeof(line), list) != NULL) {
        line[strcspn(line, "\r\n")] = 0;
        const char *slash = strrchr(line, '/');
        if (line[0] != 0 && line[0] != '#') {
            add_module(slash == NULL ? line : slash + 1);
        }
    }
    if (list != NULL) {
        fclose(list);
    }
    if (module_count == 0) {
        for (size_t index = 0; index < ARRAY_SIZE(storage_modules); index++) {
            add_module(storage_modules[index]);
        }
    }
}

static void load_module(struct module *module) {
    char path[256];
    char options[1024];
    if (module->loaded) {
        return;
    }
    snprintf(path, sizeof(path), "/lib/modules/%s", module->name);
    int fd = open(path, O_RDONLY | O_CLOEXEC);
    if (fd < 0) {
        return;
    }
    module_options(module->name, command_line, options, sizeof(options));
    module->loaded = syscall(SYS_finit_module, fd, options, 0) == 0
                     || errno == EEXIST;
    close(fd);
}

/* Finds the text after "module.ko:" in modules.dep. */
static bool find_dependencies(const char *name, const char **start, const char **end) {
    size_t length = strlen(name);
    for (const char *line = dependencies; line != NULL && *line != 0;) {
        const char *stop = strchrnul(line, '\n');
        const char *colon = memchr(line, ':', stop - line);
        if (colon != NULL && (size_t)(colon - line) >= length
            && (colon - length == line || colon[-(ptrdiff_t)length - 1] == '/')
            && same_module(colon - length, name, length)) {
            *start = colon + 1;
            *end = stop;
            return true;
        }
        line = *stop == 0 ? stop : stop + 1;
    }
    return false;
}

/* modules.dep lists everything a module needs, deepest dependency last. */
static void load_with_dependencies(struct module *module,
                                   void (*load)(struct module *)) {
    const char *start, *end;
    if (find_dependencies(module->name, &start, &end)) {
        while (end > start) {
            const char *name = end;
            while (name > start && name[-1] != ' ' && name[-1] != '/') {
                name--;
            }
            struct module *needed = find_module(name, end - name);
            if (needed != NULL) {
                load(needed);
            }
            end = name;
            while (end > start && end[-1] != ' ') {
                end--;
            }
            while (end > start && end[-1] == ' ') {
                end--;
            }
        }
    }
    load(module);
}

/*
 * Drivers that follow the panel's state look for the panel once, when they
 * load. The touch controller is one of them, so they have to wait for it.
 */
static bool needs_display(const struct module *module) {
    static const char notifier[] = "panel_event_notifier.ko";
    const char *start, *end;
    return find_dependencies(module->name, &start, &end)
           && memmem(start, end - start, notifier, strlen(notifier)) != NULL;
}

static size_t load_modules(bool display_ready) {
    size_t previous = SIZE_MAX;
    for (;;) {
        size_t waiting = 0;
        for (size_t index = 0; index < module_count; index++) {
            struct module *module = &modules[index];
            if (module->loaded || (!display_ready && needs_display(module))) {
                continue;
            }
            load_with_dependencies(module, load_module);
            waiting += !module->loaded;
        }
        if (waiting == 0 || waiting == previous) {
            return waiting;
        }
        previous = waiting;
    }
}

static bool read_boot_request(char *settings, size_t size) {
    static const char armed[] = "TABULA-RUN-ONCE ";
    static const char persistent[] = "TABULA-PRIMARY ";
    char block[RECORD_SIZE + 1] = {0};
    int fd = open(storage, O_RDONLY | O_CLOEXEC);
    if (fd < 0) {
        to_bootloader = true;
        return false;
    }
    ssize_t length = pread(fd, block, RECORD_SIZE,
                           RECORD_BASE + RECORD_BOOT * RECORD_SIZE);
    char count[32] = {0};
    ssize_t got = pread(fd, count, sizeof(count) - 1,
                        RECORD_BASE + RECORD_RETURNS * RECORD_SIZE);
    close(fd);
    unsigned long returns = strtoul(count, NULL, 10);
    if (length == RECORD_SIZE && strncmp(block, armed, strlen(armed)) == 0) {
        static const char used[RECORD_SIZE] = "TABULA-USED\n";
        snprintf(settings, size, "%s", block + strlen(armed));
        if (write_raw(RECORD_BOOT, used, sizeof(used))) {
            return true;
        }
    }
    if (length == RECORD_SIZE && strncmp(block, persistent, strlen(persistent)) == 0) {
        /* A confirmed slot no longer has a bootloader retry limit. */
        if (got != sizeof(count) - 1 || returns >= 3 || !save_returns(returns + 1)) {
            to_bootloader = true;
            finish("persistent boot retry limit or counter I/O failure");
        }
        primary = true;
        snprintf(settings, size, "%s", block + strlen(persistent));
        return true;
    }
    to_bootloader = got != sizeof(count) - 1 || returns >= UNARMED_STARTS
                    || !save_returns(returns + 1);
    return false;
}

static int show_splash(void) {
    static char output[3000];
    int status = -1;
    pid_t splash = fork();
    if (splash == 0) {
        int log = open("/splash.log", O_WRONLY | O_CREAT | O_TRUNC, 0644);
        dup2(log, STDOUT_FILENO);
        dup2(log, STDERR_FILENO);
        execl("/sbin/tabula-splash", "tabula-splash", "35", NULL);
        _exit(127);
    }
    if (splash > 0) {
        waitpid(splash, &status, 0);
    }
    read_text("/splash.log", output, sizeof(output));
    int code = WIFEXITED(status) ? WEXITSTATUS(status) : -1;
    record(RECORD_SPLASH, "splash exit %d\n%s", code, output);
    return code;
}

static void start_display(void) {
    char panel[512], touch[512], unresolved[2048] = "";
    allow_seconds(60);
    struct module *driver = find_module("msm_drm.ko", strlen("msm_drm.ko"));
    struct module substitute = {.name = "tabula-display-compat.ko"};
    if (driver != NULL) {
        load_with_dependencies(driver, load_module);
        if (!driver->loaded) {
            load_module(&substitute);
            load_with_dependencies(driver, load_module);
        }
    }
    if (!wait_for("/dev/dri/card0", 20)) {
        finish("the display driver did not start");
    }
    int splash = show_splash();
    if (splash == 3) {
        finish("the display driver selected the wrong panel");
    }
    size_t waiting = load_modules(true);
    for (size_t index = 0; index < module_count; index++) {
        size_t used = strlen(unresolved);
        if (!modules[index].loaded && used + 130 < sizeof(unresolved)) {
            snprintf(unresolved + used, sizeof(unresolved) - used, " %.127s",
                     modules[index].name);
        }
    }
    record(RECORD_MODULES, "%zu of %zu modules not loaded, substitute used: %d:%s",
           waiting, module_count, substitute.loaded, unresolved);
    read_line("/sys/module/msm_drm/parameters/dsi_display0", panel, sizeof(panel));
    read_line("/sys/module/oplus_bsp_tp_custom/parameters/dsi_display0", touch,
              sizeof(touch));
    record(RECORD_DISPLAY_DRIVER, "display and touch drivers loaded\npanel: %s\ntouch: %s",
           panel, touch);
    save_kernel_log();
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
    if (access(path, F_OK) != 0
        && mknod(path, S_IFBLK | 0600, makedev(7, number)) != 0) {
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
    info.lo_offset = ROOT_OFFSET;
    info.lo_sizelimit = ROOT_SIZE;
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
    if (mount_tree("devtmpfs", "/dev", "devtmpfs", NULL) != 0) {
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

static int remove_entry(const char *path, const struct stat *info, int kind,
                        struct FTW *place) {
    (void)info;
    (void)place;
    (void)(kind == FTW_DP ? rmdir(path) : unlink(path));
    return 0;
}

/*
 * Frees the memory that the files of the start image take, about 60 MB. It never
 * touches what is mounted below, or a file system that is not in memory.
 */
static void empty_start_image(int folder) {
    char path[40];
    struct statfs type;
    snprintf(path, sizeof(path), "/proc/self/fd/%d/.", folder);
    if (statfs(path, &type) == 0
        && (type.f_type == TMPFS_MAGIC || type.f_type == RAMFS_MAGIC)) {
        nftw(path, remove_entry, 16, FTW_DEPTH | FTW_MOUNT | FTW_PHYS);
    }
    close(folder);
}

static bool find_input(const char *wanted, char *path, size_t size) {
    for (int number = 0; number < 64; number++) {
        char attribute[96], name[128];
        snprintf(attribute, sizeof(attribute), "/sys/class/input/event%d/device/name",
                 number);
        read_line(attribute, name, sizeof(name));
        if (strcmp(name, wanted) == 0) {
            snprintf(path, size, "/dev/input/event%d", number);
            return true;
        }
    }
    return false;
}

static bool power_is_down(int device) {
    unsigned char keys[KEY_CNT / 8] = {0};
    return ioctl(device, EVIOCGKEY(sizeof(keys)), keys) >= 0
           && (keys[KEY_POWER / 8] & 1 << KEY_POWER % 8) != 0;
}

/*
 * Has the root, mounted for reading only, repaired by its own e2fsck. That looks at
 * every file only if the kernel noted an error before. Returns its result: 0 for no
 * error, with 2 for a repair that needs a restart, with 4 for damage that is left, and
 * -1 if it had to be stopped. No result keeps the phone from starting, but holding
 * Power for 4 seconds does.
 */
static int check_root(const char *device, char *report, size_t size) {
    int status = -1;
    int output = memfd_create("check", MFD_CLOEXEC);
    double end = uptime() + CHECK_SECONDS;
    allow_seconds(CHECK_SECONDS + 40);
    pid_t check = fork();
    if (check == 0) {
        dup2(output, STDOUT_FILENO);
        dup2(output, STDERR_FILENO);
        execl("/sbin/e2fsck", "e2fsck", "-p", device, NULL);
        dprintf(STDERR_FILENO, "%s", strerror(errno));
        _exit(127);
    }
    char path[64];
    int power = -1;
    double released = uptime();
    while (check > 0 && waitpid(check, &status, WNOHANG) == 0) {
        if (power < 0 && find_input("pmic_pwrkey", path, sizeof(path))) {
            power = open(path, O_RDONLY | O_CLOEXEC);
        }
        if (!power_is_down(power)) {
            released = uptime();
        }
        to_bootloader = uptime() - released >= 4;
        if (to_bootloader || uptime() >= end) {
            kill(check, SIGKILL);
            waitpid(check, &status, 0);
            break;
        }
        usleep(5000);
    }
    ssize_t length = pread(output, report, size - 1, 0);
    report[length > 0 ? length : 0] = 0;
    close(output);
    close(power);
    return check > 0 && WIFEXITED(status) ? WEXITSTATUS(status) : -1;
}

static int switch_root(const char *root_device) {
    static char report[3000];
    int start_image = open("/", O_RDONLY | O_DIRECTORY | O_CLOEXEC);
    if (mount(root_device, "/newroot", "ext4", MS_RDONLY, "errors=remount-ro") != 0) {
        console_report("tabula-init: mount root: %s", strerror(errno));
        return -1;
    }
    record(RECORD_ROOT, "root filesystem mounted from %s", root_device);
    static const char *const trees[] = {"/dev", "/proc", "/sys"};
    for (size_t index = 0; index < ARRAY_SIZE(trees); index++) {
        char target[64];
        snprintf(target, sizeof(target), "/newroot%s", trees[index]);
        mkdir_if_missing(target);
        if (mount(trees[index], target, NULL, MS_MOVE, NULL) != 0) {
            console_report("tabula-init: move %s: %s", trees[index], strerror(errno));
            return -1;
        }
    }
    if (chdir("/newroot") != 0 || mount(".", "/", NULL, MS_MOVE, NULL) != 0
        || chroot(".") != 0 || chdir("/") != 0) {
        console_report("tabula-init: switch root: %s", strerror(errno));
        return -1;
    }
    /* Only now, because until here drivers look for their firmware in it. */
    empty_start_image(start_image);
    int result = check_root(root_device, report, sizeof(report));
    if (result != 0) {
        record(RECORD_CHECK, "root filesystem check ended with %d\n%s", result, report);
    }
    if (to_bootloader) {
        finish("power held for bootloader");
    }
    if ((result & 6) == 2) {
        finish("the root filesystem was repaired");
    }
    allow_seconds(40);
    if (mount(NULL, "/", NULL, MS_REMOUNT, "errors=remount-ro") != 0) {
        console_report("tabula-init: the root stays read-only: %s", strerror(errno));
    }
    root_ready = true;
    record(RECORD_SWITCH_ROOT, "switched to the TabulaOS root filesystem, check %d\n%s",
           result, report);
    return 0;
}

/* The parts of a normal boot that the desktop needs from an init system. */
static void prepare_userspace(void) {
    static const char *const directories[] = {
        "/dev/pts", "/dev/shm", "/run/user", "/run/user/1000", "/tmp/.X11-unix"};
    mount_tree("tmpfs", "/run", "tmpfs", "mode=0755");
    mount_tree("tmpfs", "/tmp", "tmpfs", "mode=1777");
    for (size_t index = 0; index < ARRAY_SIZE(directories); index++) {
        mkdir_if_missing(directories[index]);
    }
    mount_tree("devpts", "/dev/pts", "devpts", "ptmxmode=0666,mode=0620,gid=5");
    mount_tree("tmpfs", "/dev/shm", "tmpfs", "mode=1777");
    if (chmod("/tmp/.X11-unix", 01777) != 0 || chmod("/run/user/1000", 0700) != 0
        || chown("/run/user/1000", 1000, 1000) != 0) {
        console_report("tabula-init: runtime directories: %s", strerror(errno));
    }
    if (symlink("/proc/self/fd", "/dev/fd") != 0 && errno != EEXIST) {
        console_report("tabula-init: /dev/fd: %s", strerror(errno));
    }
    if (access("/dev/dri/card0", F_OK) == 0
        && (chown("/dev/dri/card0", 0, 44) != 0 || chmod("/dev/dri/card0", 0660) != 0)) {
        console_report("tabula-init: display permissions: %s", strerror(errno));
    }
    struct ifreq loopback = {.ifr_name = "lo"};
    int network = socket(AF_INET, SOCK_DGRAM | SOCK_CLOEXEC, 0);
    if (network >= 0) {
        if (ioctl(network, SIOCGIFFLAGS, &loopback) == 0) {
            loopback.ifr_flags |= IFF_UP;
            ioctl(network, SIOCSIFFLAGS, &loopback);
        }
        close(network);
    }
}

/* The clock chip counts from zero, so Android supplies the difference. */
static void set_clock(const char *settings) {
    char offset[32], elapsed[32];
    if (!find_option(settings, "tabula.clock_offset", offset, sizeof(offset))) {
        return;
    }
    read_line("/sys/class/rtc/rtc0/since_epoch", elapsed, sizeof(elapsed));
    struct timespec now = {.tv_sec = atoll(offset) + atoll(elapsed)};
    if (elapsed[0] != 0) {
        clock_settime(CLOCK_REALTIME, &now);
    }
}

static pid_t start_session(const char *settings) {
    char timezone[64] = "", self_test[256] = "";
    find_option(settings, "tabula.tz", timezone, sizeof(timezone));
    find_option(settings, "tabula.selftest", self_test, sizeof(self_test));
    pid_t session = fork();
    if (session != 0) {
        return session;
    }
    setsid();
    int input = open("/dev/null", O_RDONLY);
    int log = open("/var/log/direct-xinit.log", O_WRONLY | O_CREAT | O_TRUNC, 0644);
    dup2(input, STDIN_FILENO);
    dup2(log, STDOUT_FILENO);
    dup2(log, STDERR_FILENO);
    clearenv();
    setenv("PATH", "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin", 1);
    setenv("HOME", "/root", 1);
    setenv("LANG", "C.UTF-8", 1);
    setenv("TABULA_TZ", timezone, 1);
    setenv("TABULA_SELF_TEST", self_test, 1);
    setenv("TABULA_PRIMARY", primary ? "1" : "0", 1);
    setenv("TABULA_POWER_OFF", POWER_OFF, 1);
    setenv("TABULA_SHELL_ENDED", SHELL_ENDED, 1);
    execl("/usr/bin/xinit", "xinit", RUNTIME "/native-session.sh", "--",
          RUNTIME "/native-xserver.sh", ":0", "-nolisten", "tcp", "-s", "0", "-dpms",
          "-nocursor", NULL);
    dprintf(STDERR_FILENO, "xinit: %s\n", strerror(errno));
    _exit(127);
}

/* Starts hardware the desktop can live without, after the desktop itself. */
static void start_hardware(void) {
    if (fork() != 0) {
        return;
    }
    setsid();
    int log = open("/var/log/native-hardware.log", O_WRONLY | O_CREAT | O_TRUNC, 0644);
    dup2(log, STDOUT_FILENO);
    dup2(log, STDERR_FILENO);
    setenv("PATH", "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin", 1);
    execl(RUNTIME "/native-hardware.sh", "native-hardware.sh", NULL);
    _exit(127);
}

static char brightness[32]; /* what to return to while the screen is blanked */

static bool screen_blanked(void) {
    return brightness[0] != 0;
}

static void toggle_screen(int touch) {
    if (brightness[0]) {
        if (write_text(BRIGHTNESS, brightness)) {
            brightness[0] = 0;
            if (touch >= 0 && ioctl(touch, EVIOCGRAB, 0) != 0) {
                console_report("tabula-init: release touchscreen: %s", strerror(errno));
            }
        }
        return;
    }
    read_line(BRIGHTNESS, brightness, sizeof(brightness));
    if (atoi(brightness) <= 0 || touch < 0 || ioctl(touch, EVIOCGRAB, 1) != 0) {
        brightness[0] = 0;
        console_report("tabula-init: cannot save brightness or grab touchscreen");
        return;
    }
    if (!write_text(BRIGHTNESS, "0\n")) {
        brightness[0] = 0;
        if (ioctl(touch, EVIOCGRAB, 0) != 0) {
            console_report("tabula-init: release touchscreen: %s", strerror(errno));
        }
    }
}

/*
 * Lights a blanked screen for a call or an alarm, and blanks it again if none of them was
 * answered and nobody touched the phone. A screen that was on is left alone.
 */
static void follow_alerts(int touch, unsigned int touches, bool power_used) {
    static const char *const wake[] = {ALERT_WAKE "call", ALERT_WAKE "clock"};
    static const char *const rest[] = {ALERT_REST "call", ALERT_REST "clock"};
    static unsigned int lit; /* one bit for each alert that needs the screen since it was lit */
    static unsigned int touches_when_lit;
    if (power_used) {
        lit = 0;
    }
    for (unsigned int alert = 0; alert < ARRAY_SIZE(wake); alert++) {
        if (unlink(wake[alert]) != 0) {
            continue;
        }
        if (screen_blanked()) {
            toggle_screen(touch);
            lit = screen_blanked() ? 0 : 1u << alert;
            touches_when_lit = touches;
        } else if (lit != 0) {
            lit |= 1u << alert;
        }
    }
    for (unsigned int alert = 0; alert < ARRAY_SIZE(rest); alert++) {
        if (unlink(rest[alert]) != 0) {
            continue;
        }
        bool last = lit == 1u << alert;
        lit &= ~(1u << alert);
        if (last && touches == touches_when_lit && !screen_blanked()) {
            toggle_screen(touch);
        }
    }
}

static const char *supervise(pid_t session, double seconds, unsigned int *touches) {
    char path[64];
    int power = -1;
    int touch = open("/dev/input/tabula-touch", O_RDONLY | O_NONBLOCK | O_CLOEXEC);
    double pressed = -1;
    double ready = -1; /* when Home was there */
    bool settled = false;
    allow_seconds(primary ? 30 : seconds + 30);
    double end = uptime() + seconds;
    for (unsigned int tick = 0; primary || uptime() < end; tick++) {
        int status;
        pid_t pid;
        while ((pid = waitpid(-1, &status, WNOHANG)) > 0) {
            if (pid == session) {
                record(RECORD_SESSION_END, "session ended with status %d", status);
                switch_off = access(POWER_OFF, F_OK) == 0;
                if (switch_off || (ready >= 0 && access(SHELL_ENDED, F_OK) == 0)) {
                    save_returns(0);
                }
                return switch_off ? "the user switched the phone off" : "the desktop stopped";
            }
        }
        if (power < 0 && tick % 10 == 0
            && find_input("pmic_pwrkey", path, sizeof(path))) {
            power = open(path, O_RDONLY | O_NONBLOCK | O_CLOEXEC);
        }
        if (primary && tick % 10 == 0) {
            allow_seconds(30);
            if (ready < 0 && power >= 0 && touch >= 0
                && access("/run/tabula-boot-ok", F_OK) == 0) {
                ready = uptime();
                record(RECORD_SESSION, "Home ready, slot A confirmed");
            }
            if (ready < 0 && tick >= 900) {
                return "persistent startup not confirmed";
            }
            if (!settled && ready >= 0 && uptime() - ready >= SETTLED_SECONDS) {
                settled = save_returns(0);
            }
        }
        struct input_event event;
        bool power_used = false;
        while (power >= 0 && read(power, &event, sizeof(event)) == sizeof(event)) {
            if (event.type != EV_KEY || event.code != KEY_POWER) {
                continue;
            }
            if (!primary && event.value == 1) {
                record(RECORD_SESSION_END, "power button pressed");
                return "the power button was pressed";
            }
            if (event.value == 1) {
                pressed = uptime();
            } else if (event.value == 0 && pressed >= 0) {
                toggle_screen(touch);
                power_used = true;
                pressed = -1;
            }
        }
        if (pressed >= 0 && uptime() - pressed >= 4) {
            to_bootloader = true;
            return "power held for bootloader";
        }
        while (touch >= 0 && read(touch, &event, sizeof(event)) == sizeof(event)) {
            *touches += event.type == EV_KEY && event.code == BTN_TOUCH && event.value == 1;
        }
        follow_alerts(touch, *touches, power_used);
        /* Of a trial that crashes, only the logs on disk are left. */
        if (tick % (primary ? 600 : 50) == 49) {
            sync();
        }
        usleep(100000);
    }
    record(RECORD_SESSION_END, "session still running at the time limit");
    return "the time limit was reached";
}

int main(void) {
    static char settings[sizeof(command_line)];
    const char *root_device = NULL;
    if (getpid() != 1) {
        fputs("tabula-init must run as PID 1\n", stderr);
        return 1;
    }
    mkdir_if_missing("/proc");
    mkdir_if_missing("/sys");
    mkdir_if_missing("/newroot");
    if (prepare_console() != 0 || mount_tree("proc", "/proc", "proc", NULL) != 0
        || mount_tree("sysfs", "/sys", "sysfs", NULL) != 0) {
        reboot(RB_AUTOBOOT);
        return 1;
    }
    start_guard(75);
    read_text("/proc/cmdline", command_line, sizeof(command_line));
    bool qemu = strstr(command_line, "tabula.qemu=1") != NULL;
    write_text("/sys/class/firmware/timeout", "1\n");
    if (!qemu || access("/lib/modules/modules.load.recovery", F_OK) == 0) {
        list_modules();
    }
    /* Otherwise a kernel crash waits in dump mode instead of restarting. */
    struct module *dump = find_module("qcom-dload-mode.ko", strlen("qcom-dload-mode.ko"));
    if (dump != NULL) {
        load_with_dependencies(dump, load_module);
        write_text("/sys/module/qcom_dload_mode/parameters/download_mode", "0\n");
    }
    load_modules(false);
    if (qemu) {
        memcpy(settings, command_line, sizeof(settings));
        root_device = wait_for("/dev/nvme0n1", 10) ? "/dev/nvme0n1" : "/dev/vda";
    } else {
        if (!find_storage(30)) {
            to_bootloader = true; /* without it, starts cannot be counted */
            finish("storage did not appear");
        }
        if (!read_boot_request(settings, sizeof(settings))) {
            restart_now();
        }
        set_clock(settings);
        record(RECORD_STORAGE, "storage ready at %s, run armed with: %s", storage, settings);
    }
    if (module_count > 0) {
        start_display();
    }
    allow_seconds(40);
    if (!qemu && configure_loop(storage, &root_device) != 0) {
        finish("the root filesystem could not be attached");
    }
    char touch[64];
    double end = uptime() + (module_count > 0 ? 3 : 0);
    while (!find_input("touchpanel", touch, sizeof(touch)) && uptime() < end) {
        usleep(100000);
    }
    if (find_input("touchpanel", touch, sizeof(touch))
        && symlink(touch, "/dev/input/tabula-touch") != 0) {
        console_report("tabula-init: touchscreen link: %s", strerror(errno));
    }
    if (switch_root(root_device) != 0) {
        finish("the root filesystem could not be mounted");
    }
    prepare_userspace();
    follow_kernel_log();
    char value[32];
    double seconds = DEFAULT_SESSION_SECONDS;
    if (find_option(settings, "tabula.seconds", value, sizeof(value)) && atoi(value) > 0) {
        seconds = atoi(value);
    }
    pid_t session = start_session(settings);
    if (primary) {
        record(RECORD_SESSION, "starting persistent desktop");
    } else {
        record(RECORD_SESSION, "desktop started for up to %.0f seconds, touchscreen %s",
               seconds, access("/dev/input/tabula-touch", F_OK) == 0 ? "found" : "missing");
    }
    if (session <= 0) {
        finish("the desktop could not be started");
    }
    start_hardware();
    unsigned int touches = 0;
    const char *reason = supervise(session, seconds, &touches);
    record(RECORD_TOUCHES, "touches seen: %u", touches);
    finish(reason);
}
