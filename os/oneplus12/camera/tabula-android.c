// tabula-android: runs programs of the phone's own Android in a sealed corner of Tabula.
//
// Android's partitions (slot B, inside "super") are attached read-only and never written. The corner has
// its own file tree, its own processes, a network of its own with nothing in it, only the devices listed
// below, and of the kernel's /proc only what proc-kept.h lists.
//
//   tabula-android mount SUPER     attach system, system_ext, vendor, odm and the driver modules of slot B, read-only,
//                                  under /run/tabula-android
//   tabula-android drivers NAME... load driver modules of slot B, in this order
//   tabula-android firmware NAME...  let the kernel find these firmware files of slot B
//   tabula-android run [--sys FOLDER] [--instead FOLDER] OWN COMMAND [ARGUMENTS]
//                                  run COMMAND (a path inside Android) in the corner; OWN is seen there as /own.
//                                  With --instead, each file under FOLDER covers Android's file of the same path
//                                  there (FOLDER/odm/etc/x covers /odm/etc/x), for this run and in the corner only.
//                                  With --sys, FOLDER is shown in place of /sys (an emulated phone uses that)
//   tabula-android release         detach everything again
#define _GNU_SOURCE
#include <dirent.h>
#include <errno.h>
#include <fcntl.h>
#include <ftw.h>
#include <glob.h>
#include <linux/audit.h>
#include <linux/capability.h>
#include <linux/filter.h>
#include <linux/loop.h>
#include <linux/seccomp.h>
#include <sched.h>
#include <signal.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/ioctl.h>
#include <sys/mount.h>
#include <sys/prctl.h>
#include <sys/stat.h>
#include <sys/syscall.h>
#include <sys/sysmacros.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

#include "proc-kept.h"

#define BASE "/run/tabula-android"

static void fail(const char *what)
{
    fprintf(stderr, "tabula-android: %s: %s\n", what, strerror(errno));
    exit(1);
}

static void folders(const char *under, const char *list)
{
    char copy[2048], path[4096], *name, *rest = copy;
    snprintf(copy, sizeof copy, "%s", list);
    while ((name = strsep(&rest, " "))) {
        snprintf(path, sizeof path, "%s/%s", under, name);
        for (char *slash = path + 1; (slash = strchr(slash, '/')); slash++) {
            *slash = 0;
            mkdir(path, 0755);
            *slash = '/';
        }
        if (mkdir(path, 0755) && errno != EEXIST) fail(path);
    }
}

static int mounted(const char *where)
{
    struct stat here, above;
    char parent[4096];
    snprintf(parent, sizeof parent, "%s/..", where);
    return !stat(where, &here) && !stat(parent, &above) && here.st_dev != above.st_dev;
}

// A read-only window on a part of a file or device. It goes away by itself when it is no longer mounted,
// so the caller has to keep the returned file open until it is.
static int window(const char *on, uint64_t offset, uint64_t size, char *path, size_t length)
{
    int control = open("/dev/loop-control", O_RDWR | O_CLOEXEC);
    if (control < 0) fail("/dev/loop-control");
    int number = ioctl(control, LOOP_CTL_GET_FREE);
    if (number < 0) fail("a free loop device");
    close(control);
    snprintf(path, length, "/dev/loop%d", number);
    int loop = open(path, O_RDONLY | O_CLOEXEC), backing = open(on, O_RDONLY | O_CLOEXEC);
    if (loop < 0) fail(path);
    if (backing < 0) fail(on);
    struct loop_config config = {.fd = backing};
    config.info.lo_offset = offset;
    config.info.lo_sizelimit = size;
    config.info.lo_flags = LO_FLAGS_READ_ONLY | LO_FLAGS_AUTOCLEAR;
    if (ioctl(loop, LOOP_CONFIGURE, &config)) fail("LOOP_CONFIGURE");
    close(backing);
    return loop;
}

static void attach(const char *on, uint64_t offset, uint64_t size, const char *type, const char *where)
{
    char loop[64];
    if (mounted(where)) return;
    int kept = window(on, offset, size, loop, sizeof loop);
    if (mount(loop, where, type, MS_RDONLY | MS_NOSUID | MS_NODEV, strcmp(type, "ext4") ? NULL : "noload")) fail(where);
    close(kept);
    printf("%s: %llu bytes at %llu of %s\n", where, (unsigned long long)size, (unsigned long long)offset, on);
}

// --- Android's table of partitions at the start of "super" (see liblp's metadata_format.h)
static uint32_t u32(const uint8_t *at) { return at[0] | at[1] << 8 | at[2] << 16 | (uint32_t)at[3] << 24; }
static uint64_t u64(const uint8_t *at) { return u32(at) | (uint64_t)u32(at + 4) << 32; }

static void partition(const char *super, const char *name, uint64_t *offset, uint64_t *size)
{
    uint8_t geometry[52], *list;
    int file = open(super, O_RDONLY | O_CLOEXEC);
    if (file < 0) fail(super);
    if (pread(file, geometry, sizeof geometry, 4096) != sizeof geometry || u32(geometry) != 0x616c4467) {
        errno = EINVAL;
        fail("no Android partition table");
    }
    uint32_t most = u32(geometry + 40), slots = u32(geometry + 44);
    if (most > (1 << 24) || slots < 2) { errno = EINVAL; fail("Android partition table"); }
    list = malloc(most);
    // Slot B's list is the second one.
    if (pread(file, list, most, 4096 * 3 + (uint64_t)most) != (ssize_t)most || u32(list) != 0x414c5030) {
        errno = EINVAL;
        fail("no list of partitions for slot B");
    }
    close(file);
    uint32_t header = u32(list + 8), parts_at = u32(list + 80), parts = u32(list + 84), part_size = u32(list + 88);
    uint32_t extents_at = u32(list + 92), extents = u32(list + 96), extent_size = u32(list + 100);
    for (uint32_t i = 0; i < parts; i++) {
        const uint8_t *part = list + header + parts_at + (uint64_t)i * part_size;
        if ((uint64_t)header + parts_at + (uint64_t)(i + 1) * part_size > most) break;
        if (strncmp((const char *)part, name, 36)) continue;
        uint32_t first = u32(part + 40), count = u32(part + 44);
        const uint8_t *extent = list + header + extents_at + (uint64_t)first * extent_size;
        if (count != 1 || first >= extents || u32(extent + 8) != 0 || u32(extent + 20) != 0) {
            errno = ENOTSUP;  // in several pieces: that would need the device mapper
            fail(name);
        }
        *size = u64(extent) * 512;
        *offset = u64(extent + 12) * 512;
        free(list);
        return;
    }
    errno = ENOENT;
    fail(name);
}

// The linker and C library of Android are an ext4 image stored inside a zip file.
static void stored_in_zip(const char *zip, const char *wanted, uint64_t *offset, uint64_t *size)
{
    uint8_t tail[65536 + 22], *directory, local[30];
    struct stat about;
    int file = open(zip, O_RDONLY | O_CLOEXEC);
    if (file < 0 || fstat(file, &about)) fail(zip);
    size_t length = about.st_size < (off_t)sizeof tail ? (size_t)about.st_size : sizeof tail;
    if (pread(file, tail, length, about.st_size - length) != (ssize_t)length) fail(zip);
    ssize_t end = (ssize_t)length - 22;
    while (end >= 0 && u32(tail + end) != 0x06054b50) end--;
    errno = EINVAL;
    if (end < 0) fail(zip);
    uint32_t entries = tail[end + 10] | tail[end + 11] << 8, bytes = u32(tail + end + 12), at = u32(tail + end + 16);
    directory = malloc(bytes);
    if (pread(file, directory, bytes, at) != (ssize_t)bytes) fail(zip);
    for (uint32_t i = 0, each = 0; i < entries && each + 46 <= bytes; i++) {
        const uint8_t *entry = directory + each;
        uint32_t name = entry[28] | entry[29] << 8, extra = entry[30] | entry[31] << 8;
        uint32_t note = entry[32] | entry[33] << 8;
        if (u32(entry) != 0x02014b50) break;
        if (name == strlen(wanted) && !memcmp(entry + 46, wanted, name)) {
            if ((entry[10] | entry[11] << 8) != 0) { errno = ENOTSUP; fail("a compressed image in the zip"); }
            if (pread(file, local, sizeof local, u32(entry + 42)) != sizeof local || u32(local) != 0x04034b50)
                fail(zip);
            *size = u32(entry + 20);
            *offset = (uint64_t)u32(entry + 42) + 30 + (local[26] | local[27] << 8) + (local[28] | local[29] << 8);
            free(directory);
            close(file);
            return;
        }
        each += 46 + name + extra + note;
    }
    errno = ENOENT;
    fail(wanted);
}

static int do_mount(const char *super)
{
    static const char *parts[][3] = {
        {"system_b", "ext4", BASE "/system_root"}, {"system_ext_b", "ext4", BASE "/system_ext"},
        {"vendor_b", "erofs", BASE "/vendor"}, {"odm_b", "erofs", BASE "/odm"},
        {"vendor_dlkm_b", "erofs", BASE "/vendor_dlkm"}};
    uint64_t offset, size;
    folders(BASE, "system_root system_ext vendor odm vendor_dlkm runtime firmware data");
    // Root's alone: no other program of the phone reads Android's files here, or what the corner's programs
    // leave in their /data, or runs a program from there.
    if (chmod(BASE, 0700)) fail(BASE);
    for (size_t i = 0; i < sizeof parts / sizeof parts[0]; i++) {
        if (mounted(parts[i][2])) continue;
        partition(super, parts[i][0], &offset, &size);
        attach(super, offset, size, parts[i][1], parts[i][2]);
    }
    if (!mounted(BASE "/runtime")) {
        const char *apex = BASE "/system_root/system/apex/com.android.runtime.apex";
        stored_in_zip(apex, "apex_payload.img", &offset, &size);
        attach(apex, offset, size, "ext4", BASE "/runtime");
    }
    return 0;
}

static int do_release(void)
{
    static const char *all[] = {"runtime", "vendor_dlkm", "odm", "vendor", "system_ext", "system_root"};
    int result = 0;
    for (size_t i = 0; i < sizeof all / sizeof all[0]; i++) {
        char path[256];
        snprintf(path, sizeof path, BASE "/%s", all[i]);
        if (mounted(path) && umount(path)) { fprintf(stderr, "%s: %s\n", path, strerror(errno)); result = 1; }
    }
    return result;
}

static int do_drivers(int count, char **names)
{
    for (int i = 0; i < count; i++) {
        char path[512];
        snprintf(path, sizeof path, BASE "/vendor_dlkm/lib/modules/%s.ko", names[i]);
        int file = open(path, O_RDONLY | O_CLOEXEC);
        if (file < 0) fail(path);
        if (syscall(SYS_finit_module, file, "", 0) && errno != EEXIST) {
            fprintf(stderr, "%s: %s\n", names[i], strerror(errno));
            return 1;
        }
        printf("%s: loaded\n", names[i]);
        close(file);
    }
    return 0;
}

// The kernel looks for firmware in the folders of this list. One more folder is added to it, with links
// to the named files only, so that no other firmware of the phone is found in a new place.
static int do_firmware(int count, char **names)
{
    const char *list = "/sys/module/firmware_class/parameters/path";
    char now[512] = "", next[600];
    int file = open(list, O_RDWR | O_CLOEXEC);
    if (file < 0) fail(list);
    ssize_t length = read(file, now, sizeof now - 1);
    if (length < 0) fail(list);
    if (length == sizeof now - 1) { errno = ENAMETOOLONG; fail(list); }  // never write back a list cut short
    now[length] = 0;
    now[strcspn(now, "\n")] = 0;
    for (int i = 0; i < count; i++) {
        char from[512], to[512];
        snprintf(from, sizeof from, BASE "/vendor/firmware/%s", names[i]);
        snprintf(to, sizeof to, BASE "/firmware/%s", names[i]);
        if (access(from, R_OK)) fail(from);
        if (symlink(from, to) && errno != EEXIST) fail(to);
    }
    if (strstr(now, BASE "/firmware")) return 0;
    size_t used = strlen(now), listed = 0;
    for (const char *each = now; *each; each++) listed += each[0] == ',' && each[1] && each[1] != ',';
    // The kernel keeps ten folders. It does not forget one that a shorter list leaves out, so only add.
    if (used && listed + 1 >= 10) { errno = ENOSPC; fail(list); }
    snprintf(next, sizeof next, "%s%s%s", now, used && now[used - 1] != ',' ? "," : "", BASE "/firmware");
    if (pwrite(file, next, strlen(next), 0) != (ssize_t)strlen(next)) fail(list);
    printf("firmware folders: %s\n", next);
    return 0;
}

static void bind(const char *from, const char *to, int read_only)
{
    if (mount(from, to, NULL, MS_BIND | MS_REC, NULL)) fail(to);
    if (read_only && mount(NULL, to, NULL, MS_BIND | MS_REMOUNT | MS_RDONLY | MS_REC, NULL)) fail(to);
}

// The corner gets its own /dev with copies of these devices only.
static void devices(const char *dev)
{
    static const char *wanted[] = {
        "null", "zero", "full", "random", "urandom", "tty", "ashmem",
        "dma_heap/system", "dma_heap/qcom,system", "dma_heap/qcom,system-uncached", "dma_heap/qcom,display",
        "dma_heap/qcom,camera", "dma_heap/qcom,camera-uncached",
        "video*", "media*", "v4l-subdev*", "synx_device"};
    for (size_t i = 0; i < sizeof wanted / sizeof wanted[0]; i++) {
        char pattern[256];
        glob_t found;
        snprintf(pattern, sizeof pattern, "/dev/%s", wanted[i]);
        if (glob(pattern, 0, NULL, &found)) continue;
        for (size_t each = 0; each < found.gl_pathc; each++) {
            struct stat about;
            char to[512];
            if (stat(found.gl_pathv[each], &about) || !S_ISCHR(about.st_mode)) continue;
            snprintf(to, sizeof to, "%s/%s", dev, found.gl_pathv[each] + 5);
            if (mknod(to, S_IFCHR | 0666, about.st_rdev)) fail(to);
        }
        globfree(&found);
    }
    // Android's programs open its shared-memory device under a second name, which ends in the id of this start
    // of the kernel and which Android's init makes. Without it the camera service cannot make the queues of an
    // opened camera.
    struct stat memory;
    char id[64] = "", to[512];
    int file = open("/proc/sys/kernel/random/boot_id", O_RDONLY | O_CLOEXEC);
    ssize_t length = file >= 0 ? read(file, id, sizeof id - 1) : -1;
    if (file >= 0) close(file);
    id[length > 0 ? length : 0] = 0;
    id[strcspn(id, "\n")] = 0;
    if (id[0] && !stat("/dev/ashmem", &memory) && S_ISCHR(memory.st_mode)) {
        snprintf(to, sizeof to, "%s/ashmem%s", dev, id);
        if (mknod(to, S_IFCHR | 0666, memory.st_rdev)) fail(to);
    }
}

// Lays one file of the folder given with --instead over Android's file of the same path in the corner, read-only.
// Only a file over a file that is there. Android's partitions do not change: the cover is part of the corner's
// own file tree and ends with the corner.
static const char *instead;
static int cover(const char *path, const struct stat *about, int kind, struct FTW *place)
{
    char to[1024];
    struct stat there;
    (void)place;
    if (kind == FTW_D) return 0;
    if (kind != FTW_F || !S_ISREG(about->st_mode)) { errno = EINVAL; fail(path); }
    snprintf(to, sizeof to, BASE "/root%s", path + strlen(instead));
    if (lstat(to, &there)) fail(to);
    if (!S_ISREG(there.st_mode)) { errno = EINVAL; fail(to); }
    bind(path, to, 1);
    printf("instead: %s\n", path + strlen(instead));
    return 0;
}

// Calls that nothing in the corner may make. The modem, the sound processor and the sensors are reached over
// sockets of one kind (QRTR), which the kernel does not keep to a network. A socket can also be opened
// without the call for it, as a request in a queue that the kernel works off (io_uring): the corner gets no
// such queue. And this kernel lets every program read its log with a call, in which the other drivers of the
// phone tell what they do.
static void refuse_calls(void)
{
    struct sock_filter rules[] = {
        BPF_STMT(BPF_LD | BPF_W | BPF_ABS, offsetof(struct seccomp_data, arch)),
        BPF_JUMP(BPF_JMP | BPF_JEQ | BPF_K, AUDIT_ARCH_AARCH64, 1, 0),
        BPF_STMT(BPF_RET | BPF_K, SECCOMP_RET_ERRNO | ENOSYS),
        BPF_STMT(BPF_LD | BPF_W | BPF_ABS, offsetof(struct seccomp_data, nr)),
        BPF_JUMP(BPF_JMP | BPF_JEQ | BPF_K, SYS_syslog, 3, 0),
        BPF_JUMP(BPF_JMP | BPF_JEQ | BPF_K, SYS_io_uring_setup, 2, 0),
        BPF_JUMP(BPF_JMP | BPF_JEQ | BPF_K, SYS_io_uring_enter, 1, 0),
        BPF_JUMP(BPF_JMP | BPF_JEQ | BPF_K, SYS_io_uring_register, 0, 1),
        BPF_STMT(BPF_RET | BPF_K, SECCOMP_RET_ERRNO | EPERM),
        BPF_JUMP(BPF_JMP | BPF_JEQ | BPF_K, SYS_socket, 0, 3),
        BPF_STMT(BPF_LD | BPF_W | BPF_ABS, offsetof(struct seccomp_data, args[0])),
        BPF_JUMP(BPF_JMP | BPF_JEQ | BPF_K, 42 /* AF_QIPCRTR */, 0, 1),
        BPF_STMT(BPF_RET | BPF_K, SECCOMP_RET_ERRNO | EAFNOSUPPORT),
        BPF_STMT(BPF_RET | BPF_K, SECCOMP_RET_ALLOW),
    };
    struct sock_fprog program = {.len = sizeof rules / sizeof rules[0], .filter = rules};
    if (prctl(PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) || prctl(PR_SET_SECCOMP, SECCOMP_MODE_FILTER, &program)) fail("seccomp");
}

// Android gives its camera service three privileges: priorities, locked memory and keeping the phone awake.
// The corner keeps those and the ones that let its root user read and own the files of its tree. Everything
// else goes, for every program started from here on: no driver loading, no mounting, no clock, no network
// settings, no restart of the phone. CAP_DAC_READ_SEARCH goes too: it adds nothing to CAP_DAC_OVERRIDE for
// the files of the tree, but it lets a program open a file by its number instead of its path
// (open_by_handle_at), and so any file of a file system of which the corner shows a part.
static void few_privileges(void)
{
    static const int kept[] = {CAP_CHOWN, CAP_DAC_OVERRIDE, CAP_FOWNER, CAP_FSETID, CAP_KILL, CAP_SETGID,
                               CAP_SETUID, CAP_IPC_LOCK, CAP_SYS_NICE, CAP_SYS_RESOURCE, CAP_BLOCK_SUSPEND};
    for (int each = 0; each <= 63; each++) {
        int keep = 0;
        for (size_t i = 0; i < sizeof kept / sizeof kept[0]; i++) keep |= kept[i] == each;
        if (!keep && prctl(PR_CAPBSET_DROP, each, 0, 0, 0) && errno != EINVAL) fail("privileges");
    }
}

// Covers what the corner is not to have of the kernel's /proc: every entry at its top that proc-kept.h does
// not list. A folder gets an empty one over it that cannot be written, and anything else the null device, so
// that reading gives nothing and writing changes nothing. A driver can add entries whenever it loads, so
// this is done again and again while the corner runs. Returns how many entries it covered, or -1 with the
// reason said.
static int cover_proc(int null)
{
    struct stat top, about;
    struct dirent *entry;
    char path[512], from[64];
    int covered = 0;
    DIR *all = opendir("/proc");
    if (!all || fstat(dirfd(all), &top)) {
        fprintf(stderr, "tabula-android: /proc: %s\n", strerror(errno));
        if (all) closedir(all);
        return -1;
    }
    snprintf(from, sizeof from, "/proc/self/fd/%d", null);
    while ((entry = readdir(all))) {
        if (entry->d_name[0] == '.' || proc_keeps(entry->d_name)) continue;
        snprintf(path, sizeof path, "/proc/%s", entry->d_name);
        // Gone again, a link, which leads to another entry or out of /proc, or covered already.
        if (lstat(path, &about) || S_ISLNK(about.st_mode) || about.st_dev != top.st_dev) continue;
        int failed = S_ISDIR(about.st_mode)
            ? mount("tmpfs", path, "tmpfs", MS_RDONLY | MS_NOSUID | MS_NODEV | MS_NOEXEC, "mode=555,size=4k")
            : mount(from, path, NULL, MS_BIND, NULL);
        if (failed && errno == ENOENT) continue;
        if (failed) {
            fprintf(stderr, "tabula-android: %s could not be covered: %s\n", path, strerror(errno));
            closedir(all);
            return -1;
        }
        covered++;
    }
    closedir(all);
    return covered;
}

static void copy(const char *from, const char *to)
{
    char data[65536];
    ssize_t length;
    int in = open(from, O_RDONLY | O_CLOEXEC), out = open(to, O_WRONLY | O_CREAT | O_TRUNC | O_CLOEXEC, 0644);
    if (in < 0) fail(from);
    if (out < 0) fail(to);
    while ((length = read(in, data, sizeof data)) > 0)
        if (write(out, data, length) != length) fail(to);
    close(in);
    close(out);
}

static int do_run(int count, char **words)
{
    const char *sys = "/sys";
    char path[512], root[] = BASE "/root";
    while (count && words[0][0] == '-') {
        if (!strcmp(words[0], "--sys") && count > 1) { sys = words[1]; words++; count--; }
        else if (!strcmp(words[0], "--instead") && count > 1) { instead = words[1]; words++; count--; }
        else { errno = EINVAL; fail(words[0]); }
        words++;
        count--;
    }
    if (count < 2) { errno = EINVAL; fail("run OWN COMMAND"); }
    const char *own = words[0];
    if (!mounted(BASE "/system_root") || !mounted(BASE "/runtime")) {
        errno = ENOENT;
        fail("Android is not attached: mount first");
    }
    // The network of its own has no connection, not even to the phone itself. Nothing leaves the corner that
    // way, and no program of Tabula that listens on a socket without a file is reached from it, as the X
    // server does. Android gives its camera service no network either.
    if (unshare(CLONE_NEWNS | CLONE_NEWPID | CLONE_NEWIPC | CLONE_NEWUTS | CLONE_NEWNET)) fail("unshare");
    pid_t first = fork();
    if (first < 0) fail("fork");
    if (first) {
        int status = 0;
        while (waitpid(first, &status, 0) != first) {}
        return WIFEXITED(status) ? WEXITSTATUS(status) : 128 + WTERMSIG(status);
    }
    // Process 1 of the corner. When it ends, the kernel ends every other process of the corner.
    prctl(PR_SET_PDEATHSIG, SIGKILL);
    if (mount(NULL, "/", NULL, MS_REC | MS_PRIVATE, NULL)) fail("private mounts");
    mkdir(root, 0755);
    if (mount("tmpfs", root, "tmpfs", MS_NOSUID, "mode=755,size=64m")) fail(root);
    folders(root, "system system_ext vendor odm apex/com.android.runtime linkerconfig dev proc sys data mnt tmp own");
    bind(BASE "/system_root/system", BASE "/root/system", 1);
    bind(BASE "/system_ext", BASE "/root/system_ext", 1);
    bind(BASE "/vendor", BASE "/root/vendor", 1);
    bind(BASE "/odm", BASE "/root/odm", 1);
    bind(BASE "/runtime", BASE "/root/apex/com.android.runtime", 1);
    bind(own, BASE "/root/own", 1);
    if (instead && nftw(instead, cover, 8, FTW_PHYS)) fail(instead);
    // What Android's programs keep stays until the phone restarts: the camera service counts its tries there.
    // The programs of an earlier run may have left anything there, links too. So nothing below it is touched
    // from here, where a link would lead into Tabula's files: its folders are made further down, from inside.
    folders(BASE, "data");
    bind(BASE "/data", BASE "/root/data", 0);
    if (mount("tmpfs", BASE "/root/mnt", "tmpfs", MS_NOSUID | MS_NODEV, "mode=755,size=16m")) fail("mnt");
    if (mount("tmpfs", BASE "/root/tmp", "tmpfs", MS_NOSUID | MS_NODEV, "mode=1777,size=64m")) fail("tmp");
    snprintf(path, sizeof path, "%s/ld.config.txt", own);
    copy(path, BASE "/root/linkerconfig/ld.config.txt");
    if (mount("tmpfs", BASE "/root/dev", "tmpfs", MS_NOSUID, "mode=755,size=1m")) fail("dev");
    folders(root, "dev/binderfs dev/socket dev/dma_heap");
    devices(BASE "/root/dev");
    if (mount("binder", BASE "/root/dev/binderfs", "binder", 0, NULL)) fail("binderfs");
    if (symlink("binderfs/binder", BASE "/root/dev/binder") || symlink("binderfs/hwbinder", BASE "/root/dev/hwbinder")
            || symlink("binderfs/vndbinder", BASE "/root/dev/vndbinder")) fail("binder links");
    chmod(BASE "/root/dev/binderfs/binder", 0666);
    chmod(BASE "/root/dev/binderfs/hwbinder", 0666);
    chmod(BASE "/root/dev/binderfs/vndbinder", 0666);
    // The kernel's settings are read-only in the corner: /sys without what is mounted inside it, and those
    // in /proc/sys.
    if (mount("proc", BASE "/root/proc", "proc", MS_NOSUID | MS_NODEV | MS_NOEXEC, NULL)) fail("proc");
    if (mount(BASE "/root/proc/sys", BASE "/root/proc/sys", NULL, MS_BIND, NULL)
            || mount(NULL, BASE "/root/proc/sys", NULL, MS_BIND | MS_REMOUNT | MS_RDONLY, NULL)) fail("proc/sys");
    if (mount(sys, BASE "/root/sys", NULL, MS_BIND, NULL)
            || mount(NULL, BASE "/root/sys", NULL, MS_BIND | MS_REMOUNT | MS_RDONLY, NULL)) fail("sys");
    if (chroot(root) || chdir("/")) fail("chroot");
    if (sethostname("android", 7)) fail("name");
    // From inside the tree, a link in /data leads to nothing that the corner's own programs could not reach.
    // Android takes programs under /data/nativetest64/vendor for ones of its vendor half, as ours must be.
    folders("", "data/vendor/camera data/local/tmp data/nativetest64/vendor data/misc mnt/vendor/persist/camera");
    bind("/own/bin", "/data/nativetest64/vendor", 1);
    // Nothing runs in the corner before the rest of /proc is covered: the phone maker's entries, and with them
    // the key that makes the kernel restart or stop. The null device is held open, so that it is still the
    // real one when an entry that appears later is covered.
    int null = open("/dev/null", O_PATH | O_CLOEXEC);
    if (null < 0) fail("/dev/null");
    int covered = cover_proc(null);
    if (covered < 0) return 1;
    printf("proc: %d entries covered\n", covered);
    refuse_calls();
    pid_t command = fork();
    if (command < 0) fail("fork");
    if (!command) {
        few_privileges();
        char *about[] = {"PATH=/system/bin:/vendor/bin", "ANDROID_ROOT=/system", "ANDROID_DATA=/data",
                         "LD_PRELOAD=/own/lib/libtabula-android.so", NULL};
        execve(words[1], words + 1, about);
        fail(words[1]);
    }
    // From here on this collects what ends in the corner, and ten times a second it covers what a driver
    // has added to /proc meanwhile. A child that ends only cuts the wait short.
    sigset_t child;
    sigemptyset(&child);
    sigaddset(&child, SIGCHLD);
    sigprocmask(SIG_BLOCK, &child, NULL);
    for (;;) {
        int status = 0;
        pid_t ended;
        while ((ended = waitpid(-1, &status, WNOHANG)) > 0)
            if (ended == command) _exit(WIFEXITED(status) ? WEXITSTATUS(status) : 128 + WTERMSIG(status));
        if (ended < 0 && errno == ECHILD) _exit(1);
        covered = cover_proc(null);
        // A corner that cannot be kept sealed ends, and everything in it with it.
        if (covered < 0) _exit(1);
        if (covered) printf("proc: %d more entries covered\n", covered);
        struct timespec pause = {.tv_nsec = 100 * 1000 * 1000};
        sigtimedwait(&child, NULL, &pause);
    }
}

int main(int count, char **words)
{
    setvbuf(stdout, NULL, _IOLBF, 0);
    if (count > 2 && !strcmp(words[1], "mount")) return do_mount(words[2]);
    if (count > 2 && !strcmp(words[1], "drivers")) return do_drivers(count - 2, words + 2);
    if (count > 2 && !strcmp(words[1], "firmware")) return do_firmware(count - 2, words + 2);
    if (count > 2 && !strcmp(words[1], "run")) return do_run(count - 2, words + 2);
    if (count == 2 && !strcmp(words[1], "release")) return do_release();
    fprintf(stderr, "usage: tabula-android mount SUPER | drivers NAME... | firmware NAME... | "
                    "run [--sys FOLDER] [--instead FOLDER] OWN COMMAND [ARGUMENTS] | release\n");
    return 2;
}
