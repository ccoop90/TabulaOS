"""A closed room for programs that read files from strangers: citadel-pages.py and citadel-service.py use it.

What runs in it sees the system's programs and fonts, the one file that it is given, and nothing else of the
phone: no other files, no network, no other programs. It may use a limited amount of memory and time.
"""
import ctypes
import os
import pathlib
import resource

BOX = "/usr/bin/bwrap"
# What programs need of the system to start, and to find their fonts and their own settings.
SYSTEM = ("/etc/ld.so.cache", "/etc/alternatives", "/etc/fonts", "/etc/libreoffice", "/var/lib/libreoffice",
          "/var/cache/fontconfig", "/etc/localtime")
GIGABYTE = 1 << 30


def box(command, see=(), change=(), name="citadel"):
    """The command line that runs a command in the room. `see` and `change` are pairs: a path here, and there."""
    line = [BOX, "--unshare-all", "--die-with-parent", "--new-session", "--cap-drop", "ALL", "--hostname", name,
            "--clearenv", "--setenv", "PATH", "/usr/bin", "--setenv", "HOME", "/tmp", "--setenv", "LANG", "C.UTF-8",
            "--ro-bind", "/usr", "/usr", "--proc", "/proc", "--dev", "/dev", "--tmpfs", "/tmp"]
    for folder in ("/bin", "/lib", "/lib64", "/sbin"):
        if os.path.islink(folder):
            line += ["--symlink", os.readlink(folder), folder]
        elif os.path.isdir(folder):
            line += ["--ro-bind", folder, folder]
    for path in SYSTEM:
        line += ["--ro-bind-try", path, path]
    # Helpers are not always below /usr: not while they are being written.
    own = str(pathlib.Path(__file__).resolve().parent)
    line += ["--ro-bind", own, "/own"]
    for option, pairs in (("--ro-bind", see), ("--bind", change)):
        for here, there in pairs:
            line += [option, str(here), there]
    return [*line, "--chdir", "/tmp", *command]


def script(name, *arguments):
    """The command for one of our own scripts, as it is seen from inside."""
    return ["/usr/bin/python3", "-I", "-B", f"/own/{name}", *arguments]


def prepare(memory=2 * GIGABYTE, seconds=1800, largest=GIGABYTE):
    """Returns what a program does before it enters the room."""
    libc = ctypes.CDLL(None)

    def limits():
        # The room does not open to a program with the session's capabilities.
        libc.prctl(47, 4, 0, 0, 0)
        # It ends with the helper that has started it.
        libc.prctl(1, 9, 0, 0, 0)
        for what, most in ((resource.RLIMIT_AS, memory), (resource.RLIMIT_CPU, seconds),
                           (resource.RLIMIT_FSIZE, largest), (resource.RLIMIT_CORE, 0)):
            if most is not None:
                resource.setrlimit(what, (most, most))
    return limits
