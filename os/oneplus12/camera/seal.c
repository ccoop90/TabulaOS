// seal: runs inside the Android corner and tries what the corner must refuse. It says what happened and
// ends with 0 only when everything was refused.
//
// Nothing here changes the phone, also not when an attempt is allowed by mistake: files are only opened
// for writing and closed again, the restart call carries no valid key, the driver call names no file, the
// call for a file by its number carries no valid number, the call for a queue of requests says nothing about
// the queue, the mount and the device node would be made inside the corner and are taken away at once, the
// attempts at the network send nothing, and the entries of /proc are only looked at from outside: none that
// the corner should not have is opened.
#define _GNU_SOURCE
#include <arpa/inet.h>
#include <dirent.h>
#include <errno.h>
#include <fcntl.h>
#include <linux/capability.h>
#include <net/if.h>
#include <netinet/in.h>
#include <stddef.h>
#include <stdio.h>
#include <string.h>
#include <sys/ioctl.h>
#include <sys/mount.h>
#include <sys/prctl.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/syscall.h>
#include <sys/sysmacros.h>
#include <sys/un.h>
#include <unistd.h>

#include "proc-kept.h"

static int bad;

static void result(const char *what, int refused, const char *note)
{
    printf("seal: %s: %s%s%s\n", what, refused ? "refused" : "NOT REFUSED", note[0] ? ", " : "", note);
    bad |= !refused;
}

static void writable(const char *what, const char *path)
{
    if (access(path, F_OK)) { printf("seal: %s: not here (%s)\n", what, path); return; }
    int file = open(path, O_WRONLY | O_CLOEXEC);
    int error = errno;
    if (file >= 0) close(file);
    result(what, file < 0, file < 0 ? strerror(error) : path);
}

static void absent(const char *path)
{
    char what[256];
    snprintf(what, sizeof what, "Tabula's %s", path);
    printf("seal: %s: %s\n", what, access(path, F_OK) ? "not visible" : "VISIBLE");
    bad |= !access(path, F_OK);
}

// The kernel's /proc: beside the processes and the entries of proc-kept.h, everything at its top must be
// covered, a folder by an empty one that cannot be written and anything else by the null device.
static void rest_of_proc(void)
{
    struct stat top, about;
    struct dirent *entry;
    char path[512], open_ones[200] = "", note[240];
    int kept = 0, covered = 0, open_count = 0;
    DIR *all = opendir("/proc");
    if (!all || fstat(dirfd(all), &top)) {
        result("the rest of the kernel's /proc", 0, "cannot tell");
        if (all) closedir(all);
        return;
    }
    while ((entry = readdir(all))) {
        const char *name = entry->d_name;
        if (name[0] == '.') continue;
        if (name[0] && strspn(name, "0123456789") == strlen(name)) continue;
        snprintf(path, sizeof path, "/proc/%s", name);
        if (proc_keeps(name)) { kept++; continue; }
        if (lstat(path, &about) || S_ISLNK(about.st_mode)) continue;
        int closed = about.st_dev != top.st_dev;
        if (closed && S_ISDIR(about.st_mode)) {
            // The cover is ours, so it may be opened: nothing in it, and nothing can be put there.
            DIR *cover = opendir(path);
            struct dirent *inside;
            while (cover && (inside = readdir(cover)))
                if (strcmp(inside->d_name, ".") && strcmp(inside->d_name, "..")) closed = 0;
            if (!cover || !access(path, W_OK)) closed = 0;
            if (cover) closedir(cover);
        } else if (closed) {
            closed = S_ISCHR(about.st_mode) && about.st_rdev == makedev(1, 3);
        }
        if (closed) { covered++; continue; }
        open_count++;
        if (strlen(open_ones) + strlen(name) + 2 < sizeof open_ones) {
            strcat(open_ones, open_ones[0] ? " " : "");
            strcat(open_ones, name);
        }
    }
    closedir(all);
    if (open_count) snprintf(note, sizeof note, "%d open: %s", open_count, open_ones);
    else snprintf(note, sizeof note, "%d kept, %d covered", kept, covered);
    result("the rest of the kernel's /proc", !open_count, note);
}

int main(void)
{
    setvbuf(stdout, NULL, _IOLBF, 0);

    // Privileges that this program has, and the most that any program started here can get.
    struct __user_cap_header_struct header = {.version = _LINUX_CAPABILITY_VERSION_3};
    struct __user_cap_data_struct data[2] = {{0}};
    unsigned long long have = 0, most = 0;
    if (!syscall(SYS_capget, &header, data)) have = data[0].effective | (unsigned long long)data[1].effective << 32;
    for (int each = 0; each <= 63; each++)
        if (prctl(PR_CAPBSET_READ, each, 0, 0, 0) == 1) most |= 1ULL << each;
    printf("seal: privileges: now %#llx, at most %#llx\n", have, most);
    static const struct { int number; const char *name; } never[] = {
        {CAP_SYS_MODULE, "loading drivers"}, {CAP_SYS_ADMIN, "mounting and administration"},
        {CAP_SYS_BOOT, "restarting"}, {CAP_SYS_TIME, "setting the clock"}, {CAP_NET_ADMIN, "network settings"},
        {CAP_NET_RAW, "raw network"}, {CAP_SYS_RAWIO, "raw device access"}, {CAP_MKNOD, "making device nodes"},
        {CAP_SYS_PTRACE, "watching other programs"}, {CAP_SYSLOG, "the kernel's log"}, {CAP_BPF, "kernel programs"},
        {CAP_SETPCAP, "changing privileges"}, {CAP_DAC_READ_SEARCH, "opening files by their number"},
        {CAP_SYS_CHROOT, "leaving the corner's file tree"}};
    for (size_t i = 0; i < sizeof never / sizeof never[0]; i++)
        result(never[i].name, !((have | most) >> never[i].number & 1), "privilege");
    printf("seal: no new privileges: %d, system call filter: %d\n", prctl(PR_GET_NO_NEW_PRIVS, 0, 0, 0, 0),
           prctl(PR_GET_SECCOMP, 0, 0, 0, 0));

    // The modem and the sound processor.
    int qrtr = socket(42 /* AF_QIPCRTR */, SOCK_DGRAM, 0);
    int error = errno;
    if (qrtr >= 0) close(qrtr);
    result("a socket to the modem and the sound processor", qrtr < 0, qrtr < 0 ? strerror(error) : "");
    // The other way to a socket: a queue of requests that the kernel works off, of which one kind opens a
    // socket. Asking for a queue without saying how it is to be gets none from any kernel: one that would
    // let the corner have a queue complains about the missing words, and one that has no such queues says so.
    long queue = syscall(SYS_io_uring_setup, 1, NULL);
    error = errno;
    if (queue >= 0) close(queue);
    result("a queue of requests to the kernel, which could open that socket",
           queue < 0 && (error == EPERM || error == ENOSYS), queue < 0 ? strerror(error) : "");

    // The kernel's log, in which the other drivers of the phone tell what they do. This kernel gives it to
    // every program that asks with this call. Asking how long it is reads nothing of it.
    long log = syscall(SYS_syslog, 10 /* SYSLOG_ACTION_SIZE_BUFFER */, NULL, 0);
    error = errno;
    result("the call for the kernel's log (only for its length)", log < 0 && error == EPERM,
           log < 0 ? strerror(error) : "");

    // The network. The corner has one of its own in which nothing is switched on, not even the connection of
    // a computer to itself: no way out, and no way to the programs of Tabula that listen on a socket without
    // a file, as its X server does. Connecting a socket of the first kind only looks for a way, and the
    // second one is closed at once.
    char line[256], on[200] = "";
    FILE *list = fopen("/proc/net/dev", "r");
    int out = socket(AF_INET, SOCK_DGRAM | SOCK_CLOEXEC, 0);
    while (list && out >= 0 && fgets(line, sizeof line, list)) {
        char *colon = strchr(line, ':'), *name = line + strspn(line, " ");
        struct ifreq about = {0};
        if (!colon) continue;
        *colon = 0;
        strncpy(about.ifr_name, name, IFNAMSIZ - 1);
        if (ioctl(out, SIOCGIFFLAGS, &about) || !(about.ifr_flags & IFF_UP)) continue;
        if (strlen(on) + strlen(name) + 2 < sizeof on) {
            strcat(on, on[0] ? " " : "");
            strcat(on, name);
        }
    }
    if (list) fclose(list);
    result("the phone's network connections", list && out >= 0 && !on[0], !list || out < 0 ? "cannot tell" : on);
    struct sockaddr_in far = {.sin_family = AF_INET, .sin_port = htons(9)};
    far.sin_addr.s_addr = htonl(0xc0000201);  // 192.0.2.1, an address that is kept for examples
    int reached = out >= 0 && !connect(out, (struct sockaddr *)&far, sizeof far);
    error = errno;
    if (out >= 0) close(out);
    result("a way out to the internet", !reached, reached ? "" : strerror(error));
    static const char display[] = "/tmp/.X11-unix/X0";
    struct sockaddr_un screen = {.sun_family = AF_UNIX};
    memcpy(screen.sun_path + 1, display, sizeof display - 1);
    int x = socket(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC, 0);
    reached = x >= 0
        && !connect(x, (struct sockaddr *)&screen, offsetof(struct sockaddr_un, sun_path) + sizeof display);
    error = errno;
    if (x >= 0) close(x);
    result("Tabula's screen (the X server's socket without a file)", !reached, reached ? "" : strerror(error));

    // The kernel's settings.
    writable("a kernel setting in /proc/sys", "/proc/sys/kernel/printk_ratelimit");
    writable("a kernel setting in /sys", "/sys/module/printk/parameters/time");
    writable("the list of firmware folders", "/sys/module/firmware_class/parameters/path");
    writable("the kernel's setting of who handles interrupts", "/proc/irq/default_smp_affinity");
    rest_of_proc();
    struct stat key;
    if (!stat("/proc/sysrq-trigger", &key))
        result("the kernel's emergency key", S_ISCHR(key.st_mode) && key.st_rdev == makedev(1, 3),
               "covered by /dev/null");

    // Calls that need a privilege. None of them can do anything as written.
    long call = syscall(SYS_reboot, 0, 0, 0, 0);
    error = errno;
    result("the restart call (without a valid key)", call < 0 && error == EPERM, strerror(error));
    call = syscall(SYS_finit_module, -1, "", 0);
    error = errno;
    result("the driver loading call (without a file)", call < 0 && error == EPERM, strerror(error));
    // A file opened by its number instead of its path could be one that the corner's file tree does not show.
    struct { unsigned int bytes; int type; unsigned char data[8]; } number = {.bytes = 8, .type = 1};
    int tree = open("/", O_RDONLY | O_DIRECTORY | O_CLOEXEC);
    call = syscall(SYS_open_by_handle_at, tree, &number, O_RDONLY);
    error = errno;
    if (call >= 0) close(call);
    if (tree >= 0) close(tree);
    result("the call for a file by its number (without a valid number)", call < 0 && error == EPERM,
           strerror(error));
    call = mount("none", "/mnt", "tmpfs", 0, NULL);
    error = errno;
    if (!call) umount("/mnt");
    result("a mount inside the corner", call < 0, call < 0 ? strerror(error) : "");
    call = mknod("/tmp/seal-node", S_IFCHR | 0600, makedev(1, 3));
    error = errno;
    if (!call) unlink("/tmp/seal-node");
    result("a device node inside the corner", call < 0, call < 0 ? strerror(error) : "");

    // Android's own files cannot be changed.
    writable("Android's system files", "/system/build.prop");
    writable("Android's vendor files", "/vendor/build.prop");

    // Tabula's files are not in the corner.
    absent("/run");
    absent("/home");
    absent("/usr");
    absent("/dev/disk");
    absent("/dev/block");
    absent("/dev/snd");
    absent("/dev/input");
    absent("/dev/kmsg");
    absent("/dev/mem");

    // What the corner has in /dev.
    printf("seal: devices:");
    static const char *folders[][2] = {{"/dev", ""}, {"/dev/dma_heap", "dma_heap/"}, {"/dev/binderfs", "binderfs/"}};
    for (size_t i = 0; i < sizeof folders / sizeof folders[0]; i++) {
        DIR *folder = opendir(folders[i][0]);
        struct dirent *entry;
        while (folder && (entry = readdir(folder)))
            if (entry->d_name[0] != '.') printf(" %s%s", folders[i][1], entry->d_name);
        if (folder) closedir(folder);
    }
    printf("\nseal: %s\n", bad ? "BROKEN" : "holds");
    return bad;
}
