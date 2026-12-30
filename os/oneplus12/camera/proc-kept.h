// What the Android corner keeps of the kernel's /proc beside its own processes: entries of the kernel itself
// that tell a program about the machine and its load. "sys" is read-only there. Every other entry at the top
// of /proc is covered in the corner (tabula-android.c), and seal.c looks from inside whether it is.
//
// The phone maker's drivers put entries of their own there, and many reach the hardware: the charger, the SIM
// cards, the loudspeakers' amplifiers, whose permanent memory is rewritten when one of their files is merely
// read, and the cameras' stabilizers, into whose memory the camera driver lets every program write. Android
// keeps its programs from them with SELinux, which Tabula does not have.
//
// Android's camera libraries name three such entries. /proc/cam_kern_fb, where they report faults to a program
// of the phone's maker that Tabula does not run, is the camera driver's and is covered like the rest: the null
// device takes what is written and gives nothing back, as the real one does. /proc/boost_pool and
// /proc/oplus_scheduler, where they would ask for memory and for processor time ahead of other programs, are
// not there at all: no driver of this phone's Android makes them.
#include <string.h>

static const char *const proc_kept[] = {
    "bootconfig", "buddyinfo", "cgroups", "cmdline", "cpuinfo", "device-tree", "devices", "filesystems",
    "interrupts", "loadavg", "meminfo", "misc", "modules", "mounts", "net", "pressure", "schedstat", "self",
    "softirqs", "stat", "swaps", "sys", "thread-self", "uptime", "version", "vmstat", "zoneinfo"};

// Whether the corner keeps this entry of /proc as it is: a process, or one of the list.
static inline int proc_keeps(const char *name)
{
    if (name[0] && strspn(name, "0123456789") == strlen(name)) return 1;
    for (size_t i = 0; i < sizeof proc_kept / sizeof proc_kept[0]; i++)
        if (!strcmp(name, proc_kept[i])) return 1;
    return 0;
}
