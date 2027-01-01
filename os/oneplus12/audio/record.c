/*
 * Gives a recording what two of the phone's microphones hear.
 *
 * Whoever connects to the socket gets the sound in packets of 20 ms. A packet begins with
 * the time of its first sample: 8 bytes, lowest first, in nanoseconds of the clock that
 * never jumps (CLOCK_MONOTONIC). The times follow the count of the samples, so a listener
 * that was too slow sees by them how much it lost. Then come the samples: 48 kHz, stereo,
 * 16 bits, lowest byte first. The listener says nothing.
 *
 * The microphones are on only as long as the connection lasts, and for one listener at
 * a time. A call needs them itself: it ends a recording, and none begins during a call.
 * This is the chain that Android uses for a video, with the microphones of a call on the
 * loudspeakers.
 */
#define _GNU_SOURCE
#include <endian.h>
#include <errno.h>
#include <pthread.h>
#include <signal.h>
#include <stdatomic.h>
#include <stdio.h>
#include <sys/socket.h>
#include <time.h>
#include <unistd.h>

#include "sound.h"

/* Values from the phone's own calibration database. */
#define STREAM_RECORD 0xb1000001
#define TAG_STREAM_CONVERTER 0xc000000b

/* What the listener has not read yet waits in the socket: about two seconds of it, or
 * as much as the kernel allows. */
#define WAITING_BYTES (400 * 1024)

static struct chain record = {
    .name = "recording",
    .link_name = MICROPHONES,
    .session = 104,
    .direction = TX,
    .format = AGM_FORMAT_PCM_S16_LE,
    .device = {1, {{KEY_DEVICE_TX, DEVICE_SPEAKER_MICS}}},
    .stream = {2, {{KEY_STREAM_TX, STREAM_RECORD}, {KEY_INSTANCE, 1}}},
    .level = {1, {{KEY_VOLUME, 0}}},
};

static int listener = -1, client = -1;
static pthread_t reader;
static atomic_bool reading;

static uint64_t now(void) {
    struct timespec time;

    clock_gettime(CLOCK_MONOTONIC, &time);
    return (uint64_t)time.tv_sec * 1000000000 + (uint64_t)time.tv_nsec;
}

/* Runs beside the main loop, which may be busy playing. */
static void *read_microphones(void *unused) {
    struct { uint64_t time; int16_t sound[BUFFER_FRAMES * CHANNELS]; } packet;
    uint64_t began = 0, frames = 0;

    (void)unused;
    while (reading) {
        size_t got = sizeof(packet.sound);

        if (check(agm_session_read(record.handle, packet.sound, &got), record.name, "reading"))
            break;
        if (!frames)
            began = now() - (uint64_t)(got / FRAME_BYTES) * 1000000000 / RATE;
        packet.time = htole64(began + frames * 1000000000 / RATE);
        frames += got / FRAME_BYTES;
        /* A full socket loses this packet. Any other failure means the listener has left. */
        if (send(client, &packet, sizeof(packet.time) + got, MSG_NOSIGNAL | MSG_DONTWAIT) < 0 &&
            errno != EAGAIN && errno != EWOULDBLOCK)
            break;
    }
    /* The main loop sees this, and ends the recording. */
    shutdown(client, SHUT_RDWR);
    return NULL;
}

static int switch_microphones(bool on) {
    struct mixer *mixer = mixer_open(0);
    int result;

    if (!mixer)
        return check(-ENODEV, "sound card", "opening the mixer");
    result = set_microphones(mixer, on, true);
    mixer_close(mixer);
    return result;
}

static int start_recording(void) {
    struct agm_media_config media = {RATE, CHANNELS, record.format, AGM_DATA_FORMAT_FIXED_POINT};
    struct agm_buffer_config buffers = {.count = BUFFER_COUNT,
                                        .size = BUFFER_FRAMES * FRAME_BYTES};
    sigset_t all, before;

    if (switch_microphones(true) || open_chain(&record, &media, &buffers) ||
        set_converter(&record, TAG_STREAM_CONVERTER, 16) || start_chain(&record))
        return -EIO;
    /* The signals that end this program have to reach the main loop. */
    sigfillset(&all);
    pthread_sigmask(SIG_BLOCK, &all, &before);
    reading = true;
    if (pthread_create(&reader, NULL, read_microphones, NULL))
        reading = false;
    pthread_sigmask(SIG_SETMASK, &before, NULL);
    return reading ? 0 : check(-EAGAIN, record.name, "reading");
}

void stop_recording(void) {
    if (client < 0)
        return;
    if (reading) {
        reading = false;
        pthread_join(reader, NULL);
    }
    close_chain(&record);
    switch_microphones(false);
    close(client);
    client = -1;
    fprintf(stderr, "recording: the microphones are off\n");
}

int open_recordings(const char *path, uid_t user, gid_t group) {
    if (find_link(&record))
        return -ENODEV;
    listener = listen_at(path, user, group);
    return listener < 0 ? -EIO : 0;
}

void watch_recordings(struct pollfd wait[RECORDING_WAITS]) {
    wait[0] = (struct pollfd){listener, POLLIN, 0};
    wait[1] = (struct pollfd){client, POLLIN, 0};
}

void serve_recordings(const struct pollfd wait[RECORDING_WAITS]) {
    const int room = WAITING_BYTES;
    int newcomer;

    /* The listener has left, or a call that just began has ended the recording already. */
    if (wait[1].revents)
        stop_recording();
    if (!wait[0].revents)
        return;
    newcomer = accept4(listener, NULL, NULL, SOCK_CLOEXEC);
    if (newcomer < 0)
        return;
    if (client >= 0 || in_call()) {
        close(newcomer);
        return;
    }
    client = newcomer;
    setsockopt(client, SOL_SOCKET, SO_SNDBUF, &room, sizeof(room));
    if (start_recording())
        stop_recording();
    else
        fprintf(stderr, "recording: the microphones are on\n");
}

void close_recordings(void) {
    stop_recording();
    if (listener >= 0)
        close(listener);
    listener = -1;
}
