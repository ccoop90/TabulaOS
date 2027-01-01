import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

SOURCE = Path(__file__).resolve().parents[1] / "os/oneplus12/shm-oneplus12.c"
# Runs a program as on the phone's kernel, which has no System V shared memory, or with a
# kernel's own that only this program sees and that is gone with it.
LAUNCHER = r"""
#define _GNU_SOURCE
#include <errno.h>
#include <linux/filter.h>
#include <linux/seccomp.h>
#include <sched.h>
#include <stddef.h>
#include <string.h>
#include <sys/prctl.h>
#include <sys/syscall.h>
#include <unistd.h>
#define MISSING(name) BPF_JUMP(BPF_JMP | BPF_JEQ | BPF_K, SYS_##name, 0, 1), \
    BPF_STMT(BPF_RET | BPF_K, SECCOMP_RET_ERRNO | ENOSYS)
int main(int count, char **words) {
    struct sock_filter filter[] = {
        BPF_STMT(BPF_LD | BPF_W | BPF_ABS, offsetof(struct seccomp_data, nr)),
        MISSING(shmget), MISSING(shmat), MISSING(shmdt), MISSING(shmctl),
        BPF_STMT(BPF_RET | BPF_K, SECCOMP_RET_ALLOW)};
    struct sock_fprog program = {sizeof(filter) / sizeof(*filter), filter};
    if (count < 3)
        return 99;
    if (!strcmp(words[1], "own")) {
        if (unshare(CLONE_NEWUSER | CLONE_NEWIPC))
            return 97;
    } else if (prctl(PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) || prctl(PR_SET_SECCOMP, SECCOMP_MODE_FILTER, &program))
        return 99;
    execvp(words[2], words + 2);
    return 98;
}
"""
MEMORY = r"""
#include <errno.h>
#include <stdio.h>
#include <string.h>
#include <sys/ipc.h>
#include <sys/shm.h>
#include <sys/wait.h>
#include <unistd.h>
#include <dirent.h>
#define CHECK(what) do { if (!(what)) { printf("line %d: %s (%s)\n", __LINE__, #what, strerror(errno)); return 1; } } while (0)
static int files(void) {
    int count = 0;
    DIR *folder = opendir("/proc/self/fd");
    while (readdir(folder)) count++;
    closedir(folder);
    return count;
}
int main(int count, char **words) {
    (void)words;
    int before = files();
    int id = shmget(IPC_PRIVATE, 100000, IPC_CREAT | 0600);
    CHECK(id >= 0);
    char *one = shmat(id, NULL, 0), *two = shmat(id, NULL, SHM_RDONLY);
    CHECK(one != (void *)-1 && two != (void *)-1 && one != two);
    CHECK(!one[0] && !one[99999]);
    strcpy(one + 99000, "written");
    CHECK(!strcmp(two + 99000, "written"));
    /* Given up at once, as Mesa does it: it stays until its last user leaves. */
    CHECK(!shmctl(id, IPC_RMID, NULL));
    char *three = shmat(id, NULL, 0);
    CHECK(three != (void *)-1 && !strcmp(three + 99000, "written"));
    /* A child has it too. What the child does with its own view is its own affair. */
    pid_t child = fork();
    if (!child) {
        strcpy(one, "child");
        _exit(shmdt(one) || shmdt(two) || shmdt(three));
    }
    int status;
    CHECK(waitpid(child, &status, 0) == child && !status && !strcmp(three, "child"));
    CHECK(!shmdt(one) && !shmdt(two) && !strcmp(three + 99000, "written") && !shmdt(three));
    errno = 0;
    CHECK(shmat(id, NULL, 0) == (void *)-1 && (errno == EINVAL || errno == EIDRM || errno == ENOSYS));
    CHECK(shmdt(three) == -1 && shmdt(NULL) == -1);
    /* Used first and given up afterwards, as cairo does it. */
    id = shmget(IPC_PRIVATE, 4096, IPC_CREAT | 0600);
    CHECK(id >= 0 && (one = shmat(id, NULL, 0)) != (void *)-1 && !shmdt(one) && !shmctl(id, IPC_RMID, NULL));
    CHECK(shmctl(id, IPC_RMID, NULL) == -1);
    CHECK(shmget(IPC_PRIVATE, 0, IPC_CREAT | 0600) == -1 && errno == EINVAL);
    CHECK(files() == before);
    /* Many pieces, and all of them come back. */
    for (int round = 0; round < 200; round++) {
        int ids[100];
        char *all[100];
        for (int i = 0; i < 100; i++) {
            CHECK((ids[i] = shmget(IPC_PRIVATE, 5000 + i, IPC_CREAT | 0600)) >= 0);
            CHECK((all[i] = shmat(ids[i], NULL, 0)) != (void *)-1);
            CHECK(!shmctl(ids[i], IPC_RMID, NULL));
            all[i][round] = i;
        }
        for (int i = 0; i < 100; i++) CHECK(all[i][round] == i && !shmdt(all[i]));
        if (round == 0) CHECK(files() == before);
    }
    /* A program that never gives anything back gets a refusal in the end, not a fault. */
    if (count > 1) {
        int taken = 0;
        while (taken < 1000 && (id = shmget(IPC_PRIVATE, 4096, IPC_CREAT | 0600)) >= 0) taken++;
        CHECK(taken > 100 && taken < 1000 && errno == ENOSPC);
    }
    puts("fine");
    return 0;
}
"""
# Shows a picture on a screen of its own and reads it back, by Mesa's way in and by cairo's.
PICTURE = r"""
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/ipc.h>
#include <sys/shm.h>
#include <xcb/xcb.h>
#define CHECK(what) do { if (!(what)) { printf("line %d: %s\n", __LINE__, #what); return 1; } } while (0)
typedef struct { unsigned long segment; int id; char *address; int read_only; } about_t;
xcb_void_cookie_t xcb_shm_attach(xcb_connection_t *, uint32_t, uint32_t, uint8_t);
xcb_void_cookie_t xcb_shm_attach_checked(xcb_connection_t *, uint32_t, uint32_t, uint8_t);
xcb_void_cookie_t xcb_shm_detach_checked(xcb_connection_t *, uint32_t);
xcb_void_cookie_t xcb_shm_put_image_checked(xcb_connection_t *, xcb_drawable_t, xcb_gcontext_t, uint16_t, uint16_t,
    uint16_t, uint16_t, uint16_t, uint16_t, int16_t, int16_t, uint8_t, uint8_t, uint8_t, uint32_t, uint32_t);
void *XOpenDisplay(const char *);
xcb_connection_t *XGetXCBConnection(void *);
int XSync(void *, int), XCloseDisplay(void *);
int XShmAttach(void *, about_t *), XShmDetach(void *, about_t *);
typedef int handler(void *, void *);
handler *XSetErrorHandler(handler *);
static int errors;
static int count_error(void *display, void *event) { (void)display, (void)event; return ++errors; }

enum { W = 300, H = 200 };
static int shown(xcb_connection_t *c, xcb_screen_t *s, uint32_t segment, uint32_t *pixels, uint32_t seed) {
    for (uint32_t i = 0; i < W * H; i++) pixels[i] = (i * 2654435761u + seed) & 0xffffff;
    xcb_pixmap_t picture = xcb_generate_id(c);
    xcb_gcontext_t gc = xcb_generate_id(c);
    xcb_create_pixmap(c, s->root_depth, picture, s->root, W, H);
    xcb_create_gc(c, gc, picture, 0, NULL);
    CHECK(!xcb_request_check(c, xcb_shm_put_image_checked(c, picture, gc, W, H, 0, 0, W, H, 0, 0, s->root_depth,
                                                          XCB_IMAGE_FORMAT_Z_PIXMAP, 0, segment, 0)));
    xcb_get_image_reply_t *image = xcb_get_image_reply(c, xcb_get_image(c, XCB_IMAGE_FORMAT_Z_PIXMAP, picture,
                                                                        0, 0, W, H, ~0), NULL);
    CHECK(image && xcb_get_image_data_length(image) == W * H * 4);
    uint32_t *back = (uint32_t *)xcb_get_image_data(image);
    for (int i = 0; i < W * H; i++) CHECK((back[i] & 0xffffff) == pixels[i]);
    free(image);
    return 0;
}
int main(void) {
    void *display = XOpenDisplay(NULL);
    CHECK(display);
    xcb_connection_t *c = XGetXCBConnection(display);
    xcb_screen_t *s = xcb_setup_roots_iterator(xcb_get_setup(c)).data;
    XSetErrorHandler(count_error);
    for (int round = 0; round < 300; round++) {
        about_t about = {0};
        about.id = shmget(IPC_PRIVATE, W * H * 4, IPC_CREAT | 0600);
        CHECK(about.id >= 0 && (about.address = shmat(about.id, NULL, 0)) != (void *)-1);
        uint32_t segment = xcb_generate_id(c);
        if (round % 2) CHECK(!shmctl(about.id, IPC_RMID, NULL));
        if (round % 3 == 0) CHECK(!xcb_request_check(c, xcb_shm_attach_checked(c, segment, about.id, 0)));
        else if (round % 3 == 1) xcb_shm_attach(c, segment, about.id, 1);
        else { CHECK(XShmAttach(display, &about) == 1); segment = about.segment; }
        CHECK(!shown(c, s, segment, (uint32_t *)about.address, round));
        /* The X server has a view of its own. */
        CHECK(!shmdt(about.address));
        if (round % 2 == 0) CHECK(!shmctl(about.id, IPC_RMID, NULL));
        if (round % 3 == 2) CHECK(XShmDetach(display, &about) == 1);
        else CHECK(!xcb_request_check(c, xcb_shm_detach_checked(c, segment)));
    }
    XSync(display, 0);
    CHECK(!errors);
    /* Numbers that are nobody's memory are refused by the server, as ever. */
    xcb_generic_error_t *error = xcb_request_check(c, xcb_shm_attach_checked(c, xcb_generate_id(c), 77, 0));
    CHECK(error);
    about_t nothing = {0, 77, NULL, 0};
    XShmAttach(display, &nothing);
    XSync(display, 0);
    CHECK(errors == 1);
    XCloseDisplay(display);
    puts("fine");
    return 0;
}
"""


class SharedMemoryTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        temporary = tempfile.TemporaryDirectory()
        cls.addClassCleanup(temporary.cleanup)
        cls.root = Path(temporary.name)
        for name, text in (("launcher", LAUNCHER), ("memory", MEMORY), ("picture", PICTURE)):
            (cls.root / f"{name}.c").write_text(text)
        libraries = [f"-l:{name}" for name in ("libX11.so.6", "libXext.so.6", "libX11-xcb.so.1",
                                               "libxcb-shm.so.0", "libxcb.so.1")]
        for output, source, *options in (
                ("shared.so", SOURCE, "-shared", "-fPIC", "-ldl"),
                ("launcher", "launcher.c"), ("memory", "memory.c"),
                ("picture", "picture.c", *libraries)):
            subprocess.run(["cc", "-O2", "-Wall", "-Wextra", "-Werror", "-o", output, source, *options],
                           cwd=cls.root, check=True)

    def run_program(self, *words, kernel="phone", library=True, **variables):
        """KERNEL is "phone", or "own": never this computer's own shared memory."""
        before = [self.root / "launcher", kernel]
        if library:
            before += ["env", f"LD_PRELOAD={self.root / 'shared.so'}"]
        result = subprocess.run([*before, self.root / words[0], *words[1:]], capture_output=True,
                                text=True, timeout=60, env={**os.environ, **variables})
        if result.returncode == 97:
            self.skipTest("a program may not have System V memory of its own here")
        self.assertEqual(result.stderr, "")
        return result.stdout.strip()

    def test_the_test_kernel_has_none(self):
        self.assertIn("Function not implemented", self.run_program("memory", library=False))

    def test_memory_is_shared_and_given_back(self):
        self.assertEqual(self.run_program("memory", "until refused"), "fine")

    def test_a_kernel_that_has_it_does_the_work(self):
        for library in (True, False):
            with self.subTest(library=library):
                self.assertEqual(self.run_program("memory", kernel="own", library=library), "fine")

    @unittest.skipUnless(shutil.which("Xvfb"), "needs Xvfb")
    def test_the_screen_program_gets_the_pictures(self):
        ready, write = os.pipe()
        server = subprocess.Popen(["Xvfb", "-displayfd", str(write), "-screen", "0", "640x480x24", "-nolisten", "tcp"],
                                  pass_fds=[write], stderr=subprocess.DEVNULL)
        self.addCleanup(lambda: (server.terminate(), server.wait()))
        os.close(write)
        with os.fdopen(ready) as number:
            display = f":{number.readline().strip()}"
        self.assertEqual(self.run_program("picture", DISPLAY=display), "fine")
        self.assertNotEqual(self.run_program("picture", DISPLAY=display, library=False), "fine")


if __name__ == "__main__":
    unittest.main()
