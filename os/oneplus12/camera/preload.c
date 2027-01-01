// Stands in for what a running Android offers to its programs: the properties, SELinux and the log.
// Loaded with LD_PRELOAD into every program of the Android corner.
//
// Properties are kept in one shared file, so that a value set by one program is seen by the others
// ("servicemanager.ready" is waited for by every client).
#define _GNU_SOURCE
#include <android/log.h>
#include <dlfcn.h>
#include <errno.h>
#include <fcntl.h>
#include <signal.h>
#include <stdarg.h>
#include <stdatomic.h>
#include <stdbool.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/file.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <sys/syscall.h>
#include <sys/system_properties.h>
#include <time.h>
#include <ucontext.h>
#include <unistd.h>

enum { MOST = 4096, NAME = 160, VALUE = 852 };
struct prop_info { _Atomic uint32_t serial; char name[NAME]; char value[VALUE]; };
struct area {
    _Atomic uint32_t count, changes, lock;
    uint32_t ready;
    uint64_t hashes[MOST];
    struct prop_info entries[MOST];
};
_Static_assert(sizeof(struct prop_info) == 1016, "entry");
static struct area *area;
static int tell;

static uint64_t hash_of(const char *name)
{
    uint64_t hash = 1469598103934665603ULL;
    for (; *name; name++) hash = (hash ^ (unsigned char)*name) * 1099511628211ULL;
    return hash ? hash : 1;
}

static struct prop_info *find(const char *name)
{
    uint64_t hash = hash_of(name);
    uint32_t count = area ? atomic_load(&area->count) : 0;
    for (uint32_t i = 0; i < count; i++)
        if (area->hashes[i] == hash && !strcmp(area->entries[i].name, name)) return &area->entries[i];
    return NULL;
}

static void take(void)
{
    for (int tries = 0; atomic_exchange(&area->lock, 1); tries++) {
        if (tries > 2000) break;  // its holder died: go on
        usleep(100);
    }
}

static int put(const char *name, const char *value)
{
    if (!area || strlen(name) >= NAME || strlen(value) >= VALUE) return -1;
    take();
    struct prop_info *entry = find(name);
    if (entry) {
        atomic_fetch_add(&entry->serial, 1);  // odd: being written
        strcpy(entry->value, value);
        atomic_fetch_add(&entry->serial, 1);
    } else if (area->count < MOST) {
        uint32_t at = area->count;
        entry = &area->entries[at];
        strcpy(entry->name, name);
        strcpy(entry->value, value);
        atomic_store(&entry->serial, 2);
        area->hashes[at] = hash_of(name);
        atomic_store(&area->count, at + 1);
    }
    atomic_fetch_add(&area->changes, 1);
    atomic_store(&area->lock, 0);
    return entry ? 0 : -1;
}

static uint32_t value_of(const struct prop_info *entry, char *value)
{
    for (;;) {
        uint32_t before = atomic_load(&((struct prop_info *)entry)->serial);
        if (before & 1) { usleep(50); continue; }
        strcpy(value, entry->value);
        if (atomic_load(&((struct prop_info *)entry)->serial) == before) return before;
    }
}

static void load(const char *path)
{
    char line[NAME + VALUE + 8];
    FILE *file = fopen(path, "re");
    while (file && fgets(line, sizeof line, file)) {
        char *equal = strchr(line, '=');
        line[strcspn(line, "\r\n")] = 0;
        if (line[0] == '#' || !equal) continue;
        *equal = 0;
        put(line, equal + 1);
    }
    if (file) fclose(file);
}

// What the bootloader says about the phone (model, hardware variant): Android's first program turns each
// "androidboot.NAME" into the property "ro.boot.NAME", and a few of them into older names as well.
static void boot(void)
{
    static const char *also[][2] = {{"ro.boot.hardware", "ro.hardware"}, {"ro.boot.serialno", "ro.serialno"},
        {"ro.boot.mode", "ro.bootmode"}, {"ro.boot.baseband", "ro.baseband"}, {"ro.boot.bootloader", "ro.bootloader"},
        {"ro.boot.revision", "ro.revision"}};
    char line[NAME + VALUE + 8], name[NAME + 8];
    FILE *file = fopen("/proc/bootconfig", "re");
    while (file && fgets(line, sizeof line, file)) {
        // androidboot.NAME = "VALUE"
        char *equal = strchr(line, '='), *value, *end;
        if (strncmp(line, "androidboot.", 12) || !equal) continue;
        for (end = equal; end > line && (end[-1] == ' ' || end[-1] == '\t'); end--) {}
        *end = 0;
        value = equal + 1 + strspn(equal + 1, " \t");
        value[strcspn(value, "\r\n")] = 0;
        if (*value == '"') { value++; value[strcspn(value, "\"")] = 0; }
        snprintf(name, sizeof name, "ro.boot.%s", line + 12);
        put(name, value);
    }
    if (file) fclose(file);
    for (size_t i = 0; i < sizeof also / sizeof also[0]; i++) {
        struct prop_info *from = find(also[i][0]);
        if (from && !find(also[i][1])) put(also[i][1], from->value);
    }
    // The general names of the product come from the first of these parts that has them.
    static const char *parts[] = {"odm", "vendor", "system_ext", "system"};
    static const char *what[] = {"brand", "device", "manufacturer", "model", "name"};
    for (size_t i = 0; i < sizeof what / sizeof what[0]; i++) {
        snprintf(name, sizeof name, "ro.product.%s", what[i]);
        for (size_t part = 0; !find(name) && part < sizeof parts / sizeof parts[0]; part++) {
            snprintf(line, sizeof line, "ro.product.%s.%s", parts[part], what[i]);
            struct prop_info *from = find(line);
            if (from) put(name, from->value);
        }
    }
    struct prop_info *device = find("ro.product.device");
    if (device && !find("ro.build.product")) put("ro.build.product", device->value);
}

__attribute__((constructor(101))) static void start(void)
{
    const char *path = getenv("TABULA_PROPERTY_AREA"), *from = getenv("TABULA_PROPERTIES");
    int file = open(path ? path : "/dev/tabula-properties", O_RDWR | O_CREAT | O_CLOEXEC, 0666);
    tell = getenv("TABULA_TELL") ? atoi(getenv("TABULA_TELL")) : 0;  // 1: where a crash was, 2: unknown properties too
    if (file >= 0 && !flock(file, LOCK_EX)) {
        struct stat about;
        bool is_new = !fstat(file, &about) && about.st_size == 0;
        if (is_new && ftruncate(file, sizeof *area)) is_new = false;
        void *memory = mmap(NULL, sizeof *area, PROT_READ | PROT_WRITE, MAP_SHARED, file, 0);
        if (memory != MAP_FAILED) {
            area = memory;
            if (!area->ready) {
                // Android's own property files, in the order in which Android reads them (a later one wins),
                // then ours.
                char *copy = strdup(from ? from
                                    : "/system/build.prop:/system_ext/etc/build.prop:/vendor/build.prop:"
                                      "/vendor/odm_dlkm/etc/build.prop:/odm/etc/build.prop:/own/properties");
                char *each, *rest = copy;
                while ((each = strsep(&rest, ":"))) load(each);
                free(copy);
                boot();
                area->ready = 1;
            }
        }
        flock(file, LOCK_UN);
    }
    if (file >= 0) close(file);
    if (!area) dprintf(2, "tabula: no property area: %s\n", strerror(errno));
    __android_log_set_logger(__android_log_stderr_logger);
}

const prop_info *__system_property_find(const char *name)
{
    struct prop_info *entry = find(name);
    if (tell > 1 && !entry) dprintf(2, "PROP? %s\n", name);
    return entry;
}
int __system_property_get(const char *name, char *value)
{
    char whole[VALUE];
    struct prop_info *entry = find(name);
    if (tell > 1 && !entry) dprintf(2, "PROP? %s\n", name);
    if (!entry) { value[0] = 0; return 0; }
    value_of(entry, whole);
    snprintf(value, PROP_VALUE_MAX, "%s", whole);
    return strlen(value);
}
void __system_property_read_callback(const prop_info *entry,
                                     void (*call)(void *, const char *, const char *, uint32_t), void *cookie)
{
    char whole[VALUE];
    uint32_t serial = value_of(entry, whole);
    call(cookie, entry->name, whole, serial);
}
int __system_property_read(const prop_info *entry, char *name, char *value)
{
    char whole[VALUE];
    value_of(entry, whole);
    if (name) snprintf(name, PROP_NAME_MAX, "%s", entry->name);
    snprintf(value, PROP_VALUE_MAX, "%s", whole);
    return strlen(value);
}
int __system_property_set(const char *name, const char *value)
{
    if (tell > 1) dprintf(2, "PROP= %s=%s\n", name, value ? value : "");
    return put(name, value ? value : "");
}
int __system_property_foreach(void (*call)(const prop_info *, void *), void *cookie)
{
    uint32_t count = area ? atomic_load(&area->count) : 0;
    for (uint32_t i = 0; i < count; i++) call(&area->entries[i], cookie);
    return 0;
}
uint32_t __system_property_serial(const prop_info *entry) { return atomic_load(&((struct prop_info *)entry)->serial); }
uint32_t __system_property_area_serial(void) { return area ? atomic_load(&area->changes) : 0; }
bool __system_property_wait(const prop_info *entry, uint32_t old, uint32_t *serial, const struct timespec *limit)
{
    struct timespec tick = {0, 20000000}, now, start;
    clock_gettime(CLOCK_MONOTONIC, &start);
    for (;;) {
        uint32_t is = entry ? __system_property_serial(entry) : __system_property_area_serial();
        if (is != old) { if (serial) *serial = is; return true; }
        clock_gettime(CLOCK_MONOTONIC, &now);
        if (limit && (now.tv_sec - start.tv_sec) * 1000000000LL + now.tv_nsec - start.tv_nsec
                > limit->tv_sec * 1000000000LL + limit->tv_nsec) return false;
        nanosleep(&tick, NULL);
    }
}
uint32_t __system_property_wait_any(uint32_t old)
{
    uint32_t now = old;
    __system_property_wait(NULL, old, &now, NULL);
    return now;
}

// --- SELinux: this kernel has none, so everybody is the same and everything is allowed
static const char who[] = "u:r:tabula:s0";
int selinux_status_open(int fallback) { (void)fallback; return 0; }
int selinux_status_updated(void) { return 0; }
void selinux_status_close(void) {}
int getcon(char **context) { *context = strdup(who); return 0; }
int getpidcon(pid_t pid, char **context) { (void)pid; *context = strdup(who); return 0; }
int selinux_check_access(const char *from, const char *to, const char *kind, const char *right, void *data)
{ (void)from; (void)to; (void)kind; (void)right; (void)data; return 0; }
int setcon(const char *context) { (void)context; return 0; }
// android::IPCThreadState::getCallingSid() const: the service manager insists on a name from binder.
const char *_ZNK7android14IPCThreadState13getCallingSidEv(void *self) { (void)self; return who; }
// android::hardware::IPCThreadState::getCallingSid() const: the same for the manager of the older services.
const char *_ZNK7android8hardware14IPCThreadState13getCallingSidEv(void *self) { (void)self; return who; }

// --- binder: without SELinux the kernel cannot name the caller. A service manager that asks for the
// name would get no call at all, so it has to become the manager the older way.
int ioctl(int file, int request, ...)
{
    va_list more;
    va_start(more, request);
    void *value = va_arg(more, void *);
    va_end(more);
    if ((unsigned)request == 0x4018620dU) { errno = EINVAL; return -1; }  // BINDER_SET_CONTEXT_MGR_EXT
    return syscall(SYS_ioctl, file, request, value);
}

// --- the always-on camera: a helper on the sensor processor that looks for faces while the screen is off. The corner
// keeps that processor from Android's camera service, which asks it for its list of cameras at each start all the
// same. Its library would wait two seconds for an answer and then give this one, that there is no such helper. The
// camera service goes on without it either way.
int QSEEAONQuerySensorInfoList(void *list) { (void)list; return 5; }

// --- a crash says where it happened
static void where(int number, uintptr_t pc)
{
    Dl_info at = {0};
    dladdr((void *)pc, &at);
    dprintf(2, "  #%02d %#lx %s (%s)\n", number, pc - (uintptr_t)at.dli_fbase, at.dli_fname ? at.dli_fname : "?",
            at.dli_sname ? at.dli_sname : "?");
}
static void crashed(int number, siginfo_t *info, void *data)
{
    ucontext_t *context = data;
    int count = 0;
    dprintf(2, "CRASH: signal %d, address %p, in process %d\n", number, info->si_addr, getpid());
    where(count++, context->uc_mcontext.pc);
    where(count++, context->uc_mcontext.regs[30]);
    for (uintptr_t *frame = (uintptr_t *)context->uc_mcontext.regs[29]; frame && count < 40;
         frame = (uintptr_t *)frame[0]) {
        where(count++, frame[1]);
        if (frame[0] <= (uintptr_t)frame) break;
    }
    _exit(128 + number);
}
__attribute__((constructor(102))) static void watch(void)
{
    struct sigaction action = {.sa_sigaction = crashed, .sa_flags = SA_SIGINFO | SA_ONSTACK};
    if (!getenv("TABULA_TELL")) return;
    sigaction(SIGSEGV, &action, NULL);
    sigaction(SIGBUS, &action, NULL);
    sigaction(SIGABRT, &action, NULL);
    sigaction(SIGILL, &action, NULL);
}
