/*
 * Checks how native-init.c ends a start of the phone: with a restart, in the bootloader
 * or switched off. It runs whole starts with a simulated clock, on files in a folder of
 * its own. The programs that native-init.c starts are only noted.
 * cc -Wall -Wextra -o /tmp/test-start scripts/test-native-init-start.c && /tmp/test-start
 */
#define _GNU_SOURCE
#include <dirent.h>
#include <errno.h>
#include <fcntl.h>
#include <ftw.h>
#include <linux/input.h>
#include <linux/magic.h>
#include <setjmp.h>
#include <signal.h>
#include <stdarg.h>
#include <stdbool.h>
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
#include <sys/vfs.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

enum outcome { NONE, RESTART, BOOTLOADER, OFF, GUARD, BROKEN };
enum check { CLEAN = 0, REPAIRED = 3, DAMAGED = 4, MISSING = 127, HANGS = 1000, STUCK };
enum { NEVER = 1000000 };

/* One start of the phone. Times are seconds after the desktop was started. */
static struct {
    int home;            /* when Home is there */
    int ends;            /* when the desktop ends */
    const char *note;    /* what it leaves behind */
    int held;            /* when somebody begins to hold Power */
    int held_in_check;   /* for how long somebody holds it from the start of the check */
    enum check check;    /* what e2fsck does */
    long memory;         /* the kind of file system the start image is in */
    enum { WORKS, UNWRITABLE, UNREADABLE } storage;
} now;

static struct {
    int syncs, checks, sessions;
    bool synced; /* nothing was written since */
} *seen;

static char folder[200];
static double seconds = 3;
static double session_start = -1;
static enum { UNMOUNTED, READ_ONLY, WRITABLE } root;
static jmp_buf parent;
static int child = 100, session, check, check_status, child_output;
static double check_start, check_end;

static void check_guard(void);

/* The place in the test folder that stands for a path on the phone. */
static const char *at(const char *path) {
    static char places[4][400];
    static unsigned int next;
    if (strncmp(path, "/proc/self/fd/", 14) == 0) {
        return path;
    }
    char *place = places[next++ % 4];
    snprintf(place, sizeof(places[0]), "%s/%s%s", folder,
             strcmp(path, "/") == 0 ? "image" : "phone", path);
    return place;
}

static void put(const char *path, const char *text) {
    char command[600];
    snprintf(command, sizeof(command), "mkdir -p \"$(dirname '%s')\"", at(path));
    if (system(command) != 0) {
        abort();
    }
    FILE *file = fopen(at(path), "w");
    if (file == NULL || fputs(text, file) < 0 || fclose(file) != 0) {
        abort();
    }
}

__attribute__((noreturn)) static void end(enum outcome outcome) {
    fflush(NULL);
    _exit(outcome);
}

static void press_power(void) {
    struct input_event event = {.type = EV_KEY, .code = KEY_POWER, .value = 1};
    int file = open(at("/dev/input/event0"), O_WRONLY | O_APPEND);
    if (write(file, &event, sizeof(event)) != sizeof(event)) {
        abort();
    }
    close(file);
}

static void pass(double time) {
    double before = seconds - session_start;
    seconds += time;
    double after = seconds - session_start;
    if (session_start >= 0) {
        if (before < now.home && after >= now.home) {
            put("/run/tabula-boot-ok", "");
        }
        if (before < now.held && after >= now.held) {
            press_power();
        }
    }
    check_guard();
}

static int fake_usleep(useconds_t time) {
    pass(time / 1e6);
    return 0;
}

static unsigned int fake_sleep(unsigned int time) {
    pass(time);
    return 0;
}

static int fake_clock(clockid_t clock, struct timespec *time) {
    (void)clock;
    time->tv_sec = (time_t)seconds;
    time->tv_nsec = (long)((seconds - (time_t)seconds) * 1e9);
    return 0;
}

static int fake_open(const char *path, int flags, ...) {
    if (strcmp(path, "/dev/sda13") == 0
        && now.storage >= ((flags & O_ACCMODE) == O_RDONLY ? UNREADABLE : UNWRITABLE)) {
        errno = EIO;
        return -1;
    }
    return open(at(path), flags, 0644);
}

static ssize_t fake_pwrite(int file, const void *data, size_t size, off_t place) {
    seen->synced = false;
    return pwrite(file, data, size, place);
}

static void fake_sync(void) {
    seen->syncs++;
    seen->synced = true;
}

static int fake_reboot(int how) {
    end(!seen->synced ? BROKEN : how == RB_POWER_OFF ? OFF : RESTART);
}

static long fake_syscall(long number, ...) {
    if (number == SYS_reboot) {
        va_list values;
        va_start(values, number);
        (void)va_arg(values, int);
        (void)va_arg(values, int);
        (void)va_arg(values, int);
        bool named = strcmp(va_arg(values, const char *), "bootloader") == 0;
        va_end(values);
        end(named ? BOOTLOADER : BROKEN);
    }
    return number == SYS_syslog ? 0 : -1;
}

static int fake_mount(const char *source, const char *target, const char *type,
                      unsigned long flags, const void *data) {
    (void)source;
    (void)data;
    if ((type != NULL && strcmp(type, "ext4") == 0)
        || ((flags & MS_REMOUNT) != 0 && strcmp(target, "/") == 0)) {
        root = flags & MS_RDONLY ? READ_ONLY : WRITABLE;
    }
    return 0;
}

static int fake_dup2(int file, int target) {
    if (target == STDOUT_FILENO) {
        child_output = file;
    }
    return target;
}

/* The fork below returned as the new process. This lets it return as the old one too. */
__attribute__((noreturn)) static void leave_child(void) {
    longjmp(parent, 1);
}

static int fake_exec(const char *program, ...) {
    if (strcmp(program, "/sbin/e2fsck") == 0) {
        seen->checks++;
        check = child;
        if (root != READ_ONLY) {
            end(BROKEN);
        }
        if (now.check == MISSING) {
            errno = ENOENT;
            return -1;
        }
        dprintf(child_output, "report of e2fsck\n");
        check_status = now.check << 8;
        check_start = seconds;
        check_end = now.check >= HANGS ? NEVER : seconds + 1;
    } else if (strcmp(program, "/usr/bin/xinit") == 0) {
        seen->sessions++;
        session = child;
        session_start = seconds;
        if (root != WRITABLE) {
            end(BROKEN);
        }
    }
    leave_child();
}

__attribute__((noreturn)) static void fake_exit(int code) {
    if (check == child) {
        check_status = code << 8;
        check_end = seconds;
    }
    leave_child();
}

static int fake_kill(pid_t process, int signal) {
    if (process == check && check != 0 && now.check != STUCK) {
        check_status = signal;
        check_end = seconds;
    }
    return 0;
}

static pid_t fake_waitpid(pid_t process, int *status, int options) {
    if (process == -1) {
        if (status == NULL || session_start < 0) {
            return -1;
        }
        if (seconds - session_start < now.ends) {
            return 0;
        }
        if (now.note != NULL) {
            put(now.note, "");
        }
        *status = 0;
        return session;
    }
    *status = 0;
    while (process == check && seconds < check_end) {
        if (options & WNOHANG) {
            return 0;
        }
        pass(0.1);
    }
    if (process == check) {
        *status = check_status;
    }
    return process;
}

static int nothing(int first, ...) {
    (void)first;
    return 0;
}

static int fake_ioctl(int file, unsigned long request, ...) {
    if (_IOC_NR(request) == _IOC_NR(EVIOCGKEY(0)) && _IOC_TYPE(request) == 'E') {
        va_list values;
        va_start(values, request);
        unsigned char *keys = va_arg(values, unsigned char *);
        va_end(values);
        memset(keys, 0, _IOC_SIZE(request));
        if (file >= 0 && check != 0 && seconds - check_start < now.held_in_check) {
            keys[KEY_POWER / 8] |= 1 << KEY_POWER % 8;
        }
    }
    return 0;
}

static int fake_statfs(const char *path, struct statfs *info) {
    int result = statfs(path, info);
    info->f_type = now.memory;
    return result;
}

/* native-init.c deletes files here, so nothing but the test folder may get through. */
static int fake_nftw(const char *path, __nftw_func_t action, int files, int flags) {
    char *place = realpath(path, NULL);
    if (place == NULL || strncmp(place, folder, strlen(folder)) != 0) {
        end(BROKEN);
    }
    free(place);
    return nftw(path, action, files, flags);
}

/* The guard is simulated by check_guard. */
#define fork() (strcmp(__func__, "start_guard") == 0 ? 99 \
                : setjmp(parent) == 0 ? (child++, 0) : child)
#define execl fake_exec
#define _exit fake_exit
#define waitpid fake_waitpid
#define kill fake_kill
#define clock_gettime fake_clock
#define usleep fake_usleep
#define sleep fake_sleep
#define open fake_open
#define pwrite fake_pwrite
#define dup2 fake_dup2
#define mount fake_mount
#define nftw fake_nftw
#define sync fake_sync
#define reboot fake_reboot
#define syscall fake_syscall
#define statfs(path, info) fake_statfs(path, info)
#define access(path, mode) access(at(path), mode)
#define fopen(path, mode) fopen(at(path), mode)
#define mkdir(path, mode) mkdir(at(path), mode)
#define opendir(path) opendir(at(path))
#define rmdir(path) rmdir(at(path))
#define unlink(path) unlink(at(path))
#define getpid() 1
#define socket(...) (-1)
#define chdir(path) nothing(0, path)
#define chmod(...) nothing(0, __VA_ARGS__)
#define chown(...) nothing(0, __VA_ARGS__)
#define chroot(path) nothing(0, path)
#define clearenv() nothing(0)
#define clock_settime(...) nothing(__VA_ARGS__)
#define fsync(file) nothing(file)
#define ioctl fake_ioctl
#define mknod(...) nothing(0, __VA_ARGS__)
#define setsid() nothing(0)
#define symlink(...) nothing(0, __VA_ARGS__)
#define main init_main
#include "../os/oneplus12/native-init.c"
#undef main
#undef _exit
#undef fork
#undef open
#undef pwrite
#undef waitpid

static void check_guard(void) {
    if (deadline != NULL && seconds > *deadline) {
        end(GUARD);
    }
}

/* The block at this number, as text. */
static const char *read_record(int number) {
    static char block[RECORD_SIZE + 1];
    int disk = open(at("/dev/sda13"), O_RDONLY);
    if (pread(disk, block, RECORD_SIZE, RECORD_BASE + number * RECORD_SIZE) != RECORD_SIZE) {
        abort();
    }
    close(disk);
    return block;
}

static void write_record(int number, const char *text) {
    char block[RECORD_SIZE] = "";
    snprintf(block, sizeof(block), "%s", text);
    int disk = open(at("/dev/sda13"), O_WRONLY | O_CREAT, 0600);
    if (pwrite(disk, block, sizeof(block), RECORD_BASE + number * RECORD_SIZE) < 0
        || ftruncate(disk, RECORD_BASE + 256 * RECORD_SIZE) != 0) {
        abort();
    }
    close(disk);
}

static void prepare(const char *request) {
    write_record(RECORD_BOOT, request);
    write_record(RECORD_RETURNS, "0\n");
    now.home = 5;
    now.ends = 1000;
    now.note = NULL;
    now.held = NEVER;
    now.held_in_check = 0;
    now.check = CLEAN;
    now.memory = TMPFS_MAGIC;
    now.storage = WORKS;
}

static enum outcome start(void) {
    int status;
    put("/dev/input/event0", "");
    unlink("/run/tabula-boot-ok");
    unlink(POWER_OFF);
    unlink("/run/user/1000/tabula-shell-ended");
    memset(seen, 0, sizeof(*seen));
    pid_t phone = fork();
    if (phone == 0) {
        if (freopen(at("/console"), "w", stderr) == NULL) {
            abort();
        }
        init_main();
        _exit(NONE);
    }
    waitpid(phone, &status, 0);
    return WIFEXITED(status) ? (enum outcome)WEXITSTATUS(status) : BROKEN;
}

static int failures;

static void expect(const char *what, long found, long wanted) {
    if (found != wanted) {
        printf("FAIL: %s: %ld, not %ld\n", what, found, wanted);
        fflush(stdout);
        failures++;
    }
}

static long returns(void) {
    return strtol(read_record(RECORD_RETURNS), NULL, 10);
}

static int remove_path(const char *path, const struct stat *info, int kind, struct FTW *place) {
    (void)info;
    (void)kind;
    (void)place;
    return remove(path);
}

int main(void) {
    static const char persistent[] = "TABULA-PRIMARY tabula.clock_offset=5";
    static const char shell_ended[] = "/run/user/1000/tabula-shell-ended";
    const char *temporary = getenv("TMPDIR");
    snprintf(folder, sizeof(folder), "%s/tabula-start-XXXXXX",
             temporary != NULL ? temporary : "/tmp");
    seen = mmap(NULL, sizeof(*seen), PROT_READ | PROT_WRITE, MAP_SHARED | MAP_ANONYMOUS, -1, 0);
    if (mkdtemp(folder) == NULL || seen == MAP_FAILED) {
        perror(folder);
        return 1;
    }
    put("/proc/cmdline", "quiet");
    put("/sys/class/block/sda13/uevent", "MAJOR=8\nPARTNAME=super\nPARTN=13\n");
    put("/sys/class/input/event0/device/name", "pmic_pwrkey\n");
    put("/sys/class/input/event1/device/name", "touchpanel\n");
    put("/dev/input/tabula-touch", "");
    put("/dev/loop-control", "");
    put("/dev/loop0", "");
    put("/dev/dri/card0", "");
    put("/run/user/1000/folder", "");

    /* No request: seven more starts, and then the bootloader, again and again. */
    prepare("TABULA-USED\n");
    for (int round = 0; round < 2; round++) {
        for (int number = 0; number < 7; number++) {
            expect("start without a request", start(), RESTART);
        }
        expect("eighth start without a request", start(), BOOTLOADER);
        expect("sessions without a request", seen->sessions, 0);
    }
    now.storage = UNREADABLE;
    expect("start with unreadable storage", start(), BOOTLOADER);
    now.storage = UNWRITABLE;
    expect("start that cannot be counted", start(), BOOTLOADER);
    write_record(RECORD_BOOT, "TABULA-RUN-ONCE tabula.seconds=60");
    expect("trial that cannot be marked", start(), BOOTLOADER);

    /* A trial runs once. */
    prepare("TABULA-RUN-ONCE tabula.seconds=60");
    expect("trial", start(), RESTART);
    expect("sessions of a trial", seen->sessions, 1);
    expect("trial writes its logs every 5 seconds", seen->syncs >= 12, true);
    expect("start after a trial", start(), RESTART);
    expect("sessions after a trial", seen->sessions, 0);

    /* Crashes soon after Home lead to the bootloader, and it can be tried again. */
    prepare(persistent);
    for (int round = 0; round < 2; round++) {
        for (int number = 1; number <= 3; number++) {
            now.ends = 5 + 38 * number;
            expect("crash soon after Home", start(), RESTART);
            expect("counted crashes", returns(), number);
        }
        expect("start after three crashes", start(), BOOTLOADER);
        expect("sessions after three crashes", seen->sessions, 0);
        expect("counter in the bootloader", returns(), 0);
    }

    /* Two minutes with Home are a good start, whatever comes then. */
    now.ends = 40;
    start();
    start();
    now.ends = 130;
    expect("crash after two minutes", start(), RESTART);
    expect("counter after two minutes", returns(), 0);

    /* What the user asked for is no crash. */
    now.ends = 20;
    now.note = shell_ended;
    for (int number = 0; number < 5; number++) {
        expect("wanted restart", start(), RESTART);
    }
    expect("counter after wanted restarts", returns(), 0);
    now.note = POWER_OFF;
    for (int number = 0; number < 5; number++) {
        expect("switched off", start(), OFF);
    }
    expect("counter after switching off", returns(), 0);

    /* A shell that ends before Home was there is one, even without an error. */
    now.home = NEVER;
    now.note = shell_ended;
    start();
    expect("counter without Home", returns(), 1);
    now.ends = NEVER;
    now.note = NULL;
    expect("Home never appears", start(), RESTART);
    expect("counter without Home", returns(), 2);

    /* Power held for four seconds. */
    prepare(persistent);
    now.held = 10;
    expect("power held", start(), BOOTLOADER);

    /* It works during the check of the root too, but not if pressed shortly. */
    prepare(persistent);
    now.check = HANGS;
    now.held_in_check = 5;
    expect("power held during the check", start(), BOOTLOADER);
    expect("sessions after power during the check", seen->sessions, 0);
    now.held_in_check = 3;
    expect("power pressed during the check", start(), RESTART);
    expect("sessions after a short press", seen->sessions, 1);

    /* A normal run writes to disk at most once a minute, and before the restart. */
    prepare(persistent);
    now.ends = 600;
    expect("ten minutes", start(), RESTART);
    expect("few syncs in ten minutes", seen->syncs <= 13, true);

    /* The root is checked before anything writes to it. No result stops the phone. */
    prepare(persistent);
    now.ends = 200;
    static const enum check results[] = {CLEAN, 1, DAMAGED, 8, MISSING, HANGS};
    for (size_t index = 0; index < ARRAY_SIZE(results); index++) {
        write_record(25, "");
        now.check = results[index];
        expect("start after a check", start(), RESTART);
        expect("checks", seen->checks, 1);
        expect("sessions after a check", seen->sessions, 1);
        expect("record of a check", read_record(25)[0] != 0, now.check != CLEAN);
        if (now.check == DAMAGED) {
            expect("report", strstr(read_record(25), "with 4\nreport of e2fsck") != NULL, true);
        }
    }
    now.check = REPAIRED;
    expect("start with a repair", start(), RESTART);
    expect("sessions with a repair", seen->sessions, 0);
    now.check = CLEAN;
    expect("start after a repair", start(), RESTART);
    expect("sessions after a repair", seen->sessions, 1);
    now.check = REPAIRED;
    expect("first repair", start(), RESTART);
    expect("second repair", start(), RESTART);
    expect("third repair", start(), RESTART);
    expect("no fourth repair", start(), BOOTLOADER);
    now.check = STUCK;
    expect("check that cannot be ended", start(), GUARD);

    /* The start image is removed, but only from memory. */
    now.check = CLEAN;
    char command[600], inside[300], outside[300];
    snprintf(inside, sizeof(inside), "%s/image/lib/modules/a.ko", folder);
    snprintf(outside, sizeof(outside), "%s/outside/file", folder);
    snprintf(command, sizeof(command),
             "cd '%s' && mkdir -p outside image/lib/modules && touch outside/file "
             "image/init image/lib/modules/a.ko && ln -s ../outside image/link", folder);
    expect("make a start image", system(command), 0);
    now.memory = EXT4_SUPER_MAGIC;
    start();
    expect("files on a disk are kept", (access)(inside, F_OK), 0);
    now.memory = TMPFS_MAGIC;
    start();
    expect("files in memory are removed", (access)(inside, F_OK), -1);
    snprintf(command, sizeof(command), "test -z \"$(ls -A '%s/image')\"", folder);
    expect("start image is empty", system(command), 0);
    expect("target of a link is kept", (access)(outside, F_OK), 0);

    /* Without storage nothing can be counted. */
    put("/sys/class/block/sda13/uevent", "MAJOR=8\nPARTNAME=other\nPARTN=13\n");
    expect("no storage", start(), BOOTLOADER);

    nftw(folder, remove_path, 16, FTW_DEPTH | FTW_PHYS);
    puts(failures == 0 ? "start: ok" : "start: FAILED");
    return failures != 0;
}
