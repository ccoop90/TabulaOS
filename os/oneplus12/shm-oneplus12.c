/*
 * Loaded into the desktop's programs with LD_PRELOAD on the OnePlus 12.
 *
 * Mesa's software renderer and cairo hand their pictures to the X server in System V shared
 * memory. Android's kernel has none, so every picture of the screen, 18 MB, went through the
 * server's socket. Here such memory is a file without a name, and the server gets the file
 * (MIT-SHM 1.2). A kernel that has System V shared memory is left to do its work.
 */
#define _GNU_SOURCE
#include <dlfcn.h>
#include <errno.h>
#include <fcntl.h>
#include <pthread.h>
#include <stdint.h>
#include <sys/ipc.h>
#include <sys/mman.h>
#include <sys/shm.h>
#include <unistd.h>

enum { PIECES = 128, PLACES = 256 };

/* A piece of memory lives until it was given up (IPC_RMID) and nobody here uses it any more.
 * Its number is its place in this list, from 1. */
static struct piece {
    size_t size; /* 0: not in use */
    int file;
    int uses;
    int given_up;
} pieces[PIECES];
static struct { void *address; struct piece *piece; } places[PLACES];
static pthread_mutex_t lock = PTHREAD_MUTEX_INITIALIZER;

static struct piece *find(int id) {
    return id > 0 && id <= PIECES && pieces[id - 1].size ? &pieces[id - 1] : NULL;
}

static void let_go(struct piece *piece) {
    if (!piece->given_up || piece->uses)
        return;
    close(piece->file);
    piece->size = 0;
}

int shmget(key_t key, size_t size, int flags) {
    int (*next)(key_t, size_t, int) = dlsym(RTLD_NEXT, "shmget");
    int id = next(key, size, flags);
    if (id >= 0 || errno != ENOSYS || key != IPC_PRIVATE)
        return id;
    if (!size) {
        errno = EINVAL;
        return -1;
    }
    int file = memfd_create("shared", MFD_CLOEXEC);
    if (file < 0)
        return -1;
    if (ftruncate(file, size)) {
        close(file);
        errno = ENOMEM;
        return -1;
    }
    pthread_mutex_lock(&lock);
    for (id = 1; id <= PIECES && pieces[id - 1].size; id++)
        ;
    if (id <= PIECES)
        pieces[id - 1] = (struct piece){.size = size, .file = file};
    pthread_mutex_unlock(&lock);
    if (id <= PIECES)
        return id;
    close(file);
    errno = ENOSPC;
    return -1;
}

void *shmat(int id, const void *address, int flags) {
    void *memory = MAP_FAILED;
    pthread_mutex_lock(&lock);
    struct piece *piece = find(id);
    if (piece) {
        int place = 0;
        while (place < PLACES && places[place].address)
            place++;
        if (address || place == PLACES)
            errno = EINVAL;
        else
            memory = mmap(NULL, piece->size, PROT_READ | (flags & SHM_RDONLY ? 0 : PROT_WRITE),
                          MAP_SHARED, piece->file, 0);
        if (memory != MAP_FAILED) {
            places[place].address = memory;
            places[place].piece = piece;
            piece->uses++;
        }
    }
    pthread_mutex_unlock(&lock);
    if (piece)
        return memory;
    void *(*next)(int, const void *, int) = dlsym(RTLD_NEXT, "shmat");
    return next(id, address, flags);
}

int shmdt(const void *address) {
    int place = 0;
    pthread_mutex_lock(&lock);
    while (place < PLACES && (!address || places[place].address != address))
        place++;
    if (place < PLACES) {
        struct piece *piece = places[place].piece;
        munmap(places[place].address, piece->size);
        places[place].address = NULL;
        piece->uses--;
        let_go(piece);
    }
    pthread_mutex_unlock(&lock);
    if (place < PLACES)
        return 0;
    int (*next)(const void *) = dlsym(RTLD_NEXT, "shmdt");
    return next(address);
}

int shmctl(int id, int command, struct shmid_ds *about) {
    pthread_mutex_lock(&lock);
    struct piece *piece = find(id);
    if (piece && command == IPC_RMID) {
        piece->given_up = 1;
        let_go(piece);
    }
    pthread_mutex_unlock(&lock);
    if (piece) {
        errno = EINVAL;
        return command == IPC_RMID ? 0 : -1;
    }
    int (*next)(int, int, struct shmid_ds *) = dlsym(RTLD_NEXT, "shmctl");
    return next(id, command, about);
}

/* A second handle on the file of a piece of memory, for the X server. */
static int file_of(int id) {
    pthread_mutex_lock(&lock);
    struct piece *piece = find(id);
    int file = piece ? fcntl(piece->file, F_DUPFD_CLOEXEC, 0) : -1;
    pthread_mutex_unlock(&lock);
    return file;
}

/* The libraries of X. A program may have loaded them for itself only. */
static void *of_library(const char *library, const char *name) {
    void *handle = dlopen(library, RTLD_LAZY);
    return handle ? dlsym(handle, name) : NULL;
}

/* Mesa's way in. The library closes the file once it is sent. */
typedef struct { unsigned int sequence; } cookie;
typedef cookie attach(void *connection, uint32_t segment, uint32_t id, uint8_t read_only);
typedef cookie attach_file(void *connection, uint32_t segment, int32_t file, uint8_t read_only);

cookie xcb_shm_attach(void *connection, uint32_t segment, uint32_t id, uint8_t read_only) {
    int file = file_of(id);
    if (file < 0)
        return ((attach *)of_library("libxcb-shm.so.0", "xcb_shm_attach"))(connection, segment, id, read_only);
    return ((attach_file *)of_library("libxcb-shm.so.0", "xcb_shm_attach_fd"))(connection, segment, file, read_only);
}

cookie xcb_shm_attach_checked(void *connection, uint32_t segment, uint32_t id, uint8_t read_only) {
    int file = file_of(id);
    if (file < 0)
        return ((attach *)of_library("libxcb-shm.so.0", "xcb_shm_attach_checked"))(connection, segment, id, read_only);
    return ((attach_file *)of_library("libxcb-shm.so.0", "xcb_shm_attach_fd_checked"))(connection, segment, file, read_only);
}

/* The way in of cairo and of GStreamer. Their calls go through Xlib, which shares its
 * connection. A refusal of the server reaches them as an error of Xlib, as before. */
struct about { unsigned long segment; int id; char *address; int read_only; };

int XShmAttach(void *display, struct about *about) {
    int file = file_of(about->id);
    if (file < 0) {
        int (*next)(void *, struct about *) = of_library("libXext.so.6", "XShmAttach");
        return next(display, about);
    }
    void *(*connection_of)(void *) = of_library("libX11-xcb.so.1", "XGetXCBConnection");
    uint32_t (*new_number)(void *) = of_library("libxcb.so.1", "xcb_generate_id");
    attach_file *share = of_library("libxcb-shm.so.0", "xcb_shm_attach_fd");
    if (!connection_of || !new_number || !share) {
        close(file);
        return 0;
    }
    void *connection = connection_of(display);
    about->segment = new_number(connection);
    share(connection, about->segment, file, about->read_only != 0);
    return 1;
}
