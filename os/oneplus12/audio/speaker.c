/*
 * Plays sound through the OnePlus 12's own speakers.
 *
 * The phone's audio processor (ADSP) does the mixing and speaker protection.
 * This program asks it to build the "music to speaker" chain that Android
 * uses, gives the protection each speaker's factory-measured resistance, and
 * feeds it sound. It never uses the amplifier's calibration controls, which
 * write the amplifier's permanent memory.
 *
 *   tabula-speaker --tone HZ [--seconds N] [--level DB] [--volume N] [--sense FILE]
 *                                   FILE gets the amplifiers' own voltage and
 *                                   current readings (48 kHz, 2 x 32 bits)
 *   tabula-speaker --fifo PATH [--calls SOCKET] [--microphone SOCKET]
 *                                   48 kHz, stereo, 16-bit samples. The first SOCKET is
 *                                   for phone calls (call.c), the second gives the
 *                                   microphones to a recording (record.c)
 *   tabula-speaker --list           show what the sound card offers
 *
 * Build: cc -o tabula-speaker speaker.c call.c record.c -lagm -ltinyalsa -lm -lpthread
 */
#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <math.h>
#include <pthread.h>
#include <signal.h>
#include <stdatomic.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/un.h>
#include <time.h>
#include <unistd.h>

#include "sound.h"

#define IDLE_MS 3000

/* More keys and values from the phone's own calibration database. */
#define STREAM_DEEP_BUFFER 0xa1000001
#define DEVICE_PP_MUSIC 0xac000002
#define DEVICE_SPEAKER_SENSE 0xa3000009
#define STREAM_RAW_RECORD 0xb1000009

#define TAG_STREAM_VOLUME 0xc0000007
#define TAG_PROTECTION 0xc000010a
#define PARAM_CONVERTER_FORMAT 0x08001024
#define PARAM_MASTER_GAIN 0x08001035
#define PARAM_PROTECTION_COMMAND 0x1800b921
#define PROTECTION_MODULE 0x1700b911
#define FULL_GAIN 8192

/* The calibration counts volume backwards: step 0 is full volume and step 15 is
 * muted. Everywhere else here, 0 is muted and VOLUME_MAX is full volume. */
#define VOLUME_MAX 15

/* The range the driver accepts for this phone, in milliohms. */
#define RESISTANCE_MIN 5000
#define RESISTANCE_MAX 8000
#define RESISTANCE_DEFAULT 6000

struct param_header {
    uint32_t instance, param, size, error;
};

struct tag_module { uint32_t module, instance; };
struct tag_entry {
    uint32_t tag, count;
    struct tag_module modules[];
};
struct tag_list {
    uint32_t count;
    uint8_t entries[];
};

static volatile sig_atomic_t stopping;
static FILE *sense_file;
static pthread_t sense_reader;
static atomic_bool sense_reading;
static int resistance[CHANNELS] = {RESISTANCE_DEFAULT, RESISTANCE_DEFAULT};

static struct chain player = {
    .name = "speaker",
    .link_name = AMPLIFIERS,
    .session = 100,
    .direction = RX,
    .format = AGM_FORMAT_PCM_S24_LE,
    .device = {2, {{KEY_DEVICE_RX, DEVICE_SPEAKER}, {KEY_DEVICE_PP_RX, DEVICE_PP_MUSIC}}},
    .tuning = {1, {{KEY_SPEAKER_TUNING, TUNING_NORMAL}}},
    .stream = {2, {{KEY_STREAM_RX, STREAM_DEEP_BUFFER}, {KEY_INSTANCE, 1}}},
    .level = {1, {{KEY_VOLUME, 0}}},
};
static struct chain sense = {
    .name = "speaker feedback",
    .link_name = "MI2S-LPAIF-TX-SECONDARY",
    .session = 101,
    .direction = TX,
    .format = AGM_FORMAT_PCM_S32_LE,
    .device = {1, {{KEY_DEVICE_TX, DEVICE_SPEAKER_SENSE}}},
};

static void on_signal(int number) {
    (void)number;
    stopping = 1;
}

int check(int result, const char *name, const char *step) {
    if (result)
        fprintf(stderr, "tabula-speaker: %s: %s failed (%d)\n", name, step, result);
    return result;
}

int listen_at(const char *path, uid_t user, gid_t group) {
    struct sockaddr_un address = {.sun_family = AF_UNIX};
    mode_t mask;
    int listener, failed;

    if (strlen(path) >= sizeof(address.sun_path)) {
        check(-ENAMETOOLONG, path, "listening");
        return -1;
    }
    strcpy(address.sun_path, path);
    unlink(path);
    listener = socket(AF_UNIX, SOCK_SEQPACKET | SOCK_CLOEXEC, 0);
    mask = umask(0177);
    failed = listener < 0 || bind(listener, (struct sockaddr *)&address, sizeof(address)) ||
             chown(path, user, group) || listen(listener, 4);
    umask(mask);
    if (failed) {
        check(errno, path, "listening");
        if (listener >= 0)
            close(listener);
        return -1;
    }
    return listener;
}

/* Layout: number of graph keys, keys, number of calibration keys, keys,
 * property id, number of properties. */
static size_t metadata(uint32_t *out, const struct keys *graph, const struct keys *cal) {
    const struct keys *const both[] = {graph, cal};
    uint32_t *at = out;

    for (int i = 0; i < 2; i++) {
        *at++ = both[i]->count;
        memcpy(at, both[i]->list, both[i]->count * sizeof(both[i]->list[0]));
        at += both[i]->count * 2;
    }
    *at++ = 0;
    *at++ = 0;
    return (size_t)(at - out) * sizeof(*out);
}

/* Shows every link when chain is NULL. */
int find_link(struct chain *chain) {
    struct aif_info *all;
    size_t count = 0;
    bool found = !chain;

    if (check(agm_get_aif_info_list(NULL, &count), "sound card", "listing links") || !count)
        return -ENODEV;
    all = calloc(count, sizeof(*all));
    if (!all)
        return -ENOMEM;
    if (check(agm_get_aif_info_list(all, &count), "sound card", "listing links")) {
        free(all);
        return -ENODEV;
    }
    for (size_t i = 0; i < count; i++) {
        if (!chain) {
            printf("%zu %s\n", i, all[i].aif_name);
        } else if (!strcmp(all[i].aif_name, chain->link_name)) {
            chain->link = i;
            found = true;
        }
    }
    free(all);
    return found ? 0 : check(-ENODEV, chain->name, chain->link_name);
}

int open_chain(struct chain *chain, struct agm_media_config *media,
               struct agm_buffer_config *buffers) {
    struct agm_media_config link = {RATE, CHANNELS, chain->format, AGM_DATA_FORMAT_FIXED_POINT};
    struct agm_buffer_config none = {0};
    struct agm_session_config config = {
        .dir = chain->direction,
        .sess_mode = buffers ? AGM_SESSION_DEFAULT : AGM_SESSION_NO_HOST,
        .data_mode = AGM_DATA_BLOCKING,
    };
    uint32_t data[16];
    size_t size = metadata(data, &chain->device, &chain->tuning);

    if (check(agm_aif_set_media_config(chain->link, &link), chain->name, "format") ||
        check(agm_aif_set_metadata(chain->link, size, (uint8_t *)data), chain->name, "link keys"))
        return -EIO;
    if (chain->stream.count) {
        size = metadata(data, &chain->stream, &chain->level);
        if (check(agm_session_set_metadata(chain->session, size, (uint8_t *)data), chain->name,
                  "sound keys"))
            return -EIO;
    }
    if (check(agm_session_aif_connect(chain->session, chain->link, true), chain->name, "link"))
        return -EIO;
    if (check(agm_session_open(chain->session, config.sess_mode, &chain->handle), chain->name,
              "opening")) {
        agm_session_aif_connect(chain->session, chain->link, false);
        chain->handle = 0;
        return -EIO;
    }
    if (buffers)
        config.start_threshold = chain->direction == RX ? buffers->size : 1;
    if (check(agm_session_set_config(chain->handle, &config, media ? media : &link,
                                     buffers ? buffers : &none), chain->name, "setup")) {
        close_chain(chain);
        return -EIO;
    }
    return 0;
}

int start_chain(struct chain *chain) {
    if (check(agm_session_prepare(chain->handle), chain->name, "preparing") ||
        check(agm_session_start(chain->handle), chain->name, "starting"))
        return -EIO;
    chain->started = true;
    return 0;
}

void stop_chain(struct chain *chain) {
    if (chain->started)
        agm_session_stop(chain->handle);
    chain->started = false;
}

void close_chain(struct chain *chain) {
    if (!chain->handle)
        return;
    stop_chain(chain);
    agm_session_close(chain->handle);
    agm_session_aif_connect(chain->session, chain->link, false);
    chain->handle = 0;
}

/* Read-only: the resistance the factory measured, kept by each amplifier.
 * Do not read "R" in the same folder. That starts a new measurement. */
static void read_resistance(void) {
    static const char *const files[CHANNELS] = {"/proc/tfa98xx-34/r_impedance",
                                                "/proc/tfa98xx-35/r_impedance"};

    for (int i = 0; i < CHANNELS; i++) {
        FILE *file = fopen(files[i], "r");
        int value = 0;

        if (file) {
            if (fscanf(file, " Prim:%d", &value) != 1)
                value = 0;
            fclose(file);
        }
        if (value >= RESISTANCE_MIN && value <= RESISTANCE_MAX)
            resistance[i] = value;
        fprintf(stderr, "speaker %d: amplifier reports %d, using %d milliohm\n", i,
                value, resistance[i]);
    }
}

int set_control(struct mixer *mixer, const char *name, const char *value) {
    struct mixer_ctl *control = mixer_get_ctl_by_name(mixer, name);

    if (!control)
        return check(-ENOENT, "sound card", name);
    return check(mixer_ctl_get_type(control) == MIXER_CTL_TYPE_ENUM
                     ? mixer_ctl_set_enum_by_string(control, value)
                     : mixer_ctl_set_value(control, 0, atoi(value)),
                 "sound card", name);
}

static int choose_speakers(void) {
    struct mixer *mixer = mixer_open(0);
    int result;

    if (!mixer)
        return check(-ENODEV, "sound card", "opening the mixer");
    result = set_control(mixer, "TFA_CHIP_SELECTOR", "3");
    if (!result)
        result = set_control(mixer, "TFA Profile", "speaker");
    mixer_close(mixer);
    return result;
}

uint32_t tagged(struct chain *chain, uint32_t tag, uint32_t module) {
    struct tag_list *list;
    uint32_t found = 0;
    size_t size = 0;
    uint8_t *at, *end;

    if (agm_session_aif_get_tag_module_info(chain->session, chain->link, NULL, &size) ||
        size < sizeof(*list))
        return 0;
    list = calloc(1, size);
    if (!list)
        return 0;
    if (!agm_session_aif_get_tag_module_info(chain->session, chain->link, list, &size)) {
        at = list->entries;
        end = (uint8_t *)list + size;
        for (uint32_t i = 0; i < list->count && at + sizeof(struct tag_entry) <= end; i++) {
            struct tag_entry *entry = (struct tag_entry *)at;

            at += sizeof(*entry) + entry->count * sizeof(struct tag_module);
            if (at > end)
                break;
            for (uint32_t m = 0; entry->tag == tag && m < entry->count; m++)
                if (!module || entry->modules[m].module == module)
                    found = entry->modules[m].instance;
        }
    }
    free(list);
    return found;
}

int send_param(struct chain *chain, uint32_t instance, uint32_t param, const void *data,
               uint32_t size, const char *step) {
    uint8_t buffer[128] __attribute__((aligned(8))) = {0};
    struct param_header *header = (struct param_header *)buffer;
    size_t total = (sizeof(*header) + size + 7) & ~(size_t)7;

    if (!instance || total > sizeof(buffer))
        return check(-ENOENT, chain->name, step);
    header->instance = instance;
    header->param = param;
    header->size = size;
    memcpy(buffer + sizeof(*header), data, size);
    return check(agm_session_aif_set_params(chain->session, chain->link, buffer, total),
                 chain->name, step);
}

int protect_speakers(struct chain *chain) {
    /* Speaker protection command: set the resistance of both speakers. */
    uint8_t command[12] = {0x00, 0x81, 0x05};

    for (int i = 0; i < CHANNELS; i++) {
        uint32_t value = (uint32_t)((uint64_t)resistance[i] * 65536 / 1000);

        command[3 + i * 3] = value >> 16;
        command[4 + i * 3] = value >> 8;
        command[5 + i * 3] = value;
    }
    return send_param(chain, tagged(chain, TAG_PROTECTION, PROTECTION_MODULE),
                      PARAM_PROTECTION_COMMAND, command, sizeof(command), "protection");
}

int set_converter(struct chain *chain, uint32_t tag, int bits) {
    struct { int32_t rate; int16_t bits, channels; uint16_t map[CHANNELS]; } format =
        {RATE, (int16_t)bits, CHANNELS, {1, 2}};

    return send_param(chain, tagged(chain, tag, 0), PARAM_CONVERTER_FORMAT, &format,
                      sizeof(format), "converter format");
}

/* Runs beside the player, which is busy writing. */
static void *read_sense(void *unused) {
    static int32_t data[BUFFER_FRAMES * CHANNELS];

    (void)unused;
    while (sense_reading) {
        size_t got = sizeof(data);

        if (check(agm_session_read(sense.handle, data, &got), sense.name, "reading"))
            break;
        fwrite(data, 1, got, sense_file);
    }
    return NULL;
}

int open_sense(void) {
    struct agm_media_config media = {RATE, CHANNELS, sense.format, AGM_DATA_FORMAT_FIXED_POINT};
    struct agm_buffer_config buffers = {.count = BUFFER_COUNT,
                                        .size = BUFFER_FRAMES * CHANNELS * sizeof(int32_t)};

    if (sense_file) {
        sense.stream = (struct keys){1, {{KEY_STREAM_TX, STREAM_RAW_RECORD}}};
        sense.level = (struct keys){1, {{KEY_VOLUME, 0}}};
    }
    if (open_chain(&sense, sense_file ? &media : NULL, sense_file ? &buffers : NULL))
        return -EIO;
    if (start_chain(&sense)) {
        close_chain(&sense);
        return -EIO;
    }
    if (sense_file) {
        sense_reading = true;
        if (pthread_create(&sense_reader, NULL, read_sense, NULL))
            sense_reading = false;
    }
    return 0;
}

void close_sense(void) {
    if (sense_reading) {
        sense_reading = false;
        pthread_join(sense_reader, NULL);
    }
    close_chain(&sense);
}

int start_player(uint32_t device) {
    struct agm_media_config media = {RATE, CHANNELS, AGM_FORMAT_PCM_S16_LE,
                                     AGM_DATA_FORMAT_FIXED_POINT};
    struct agm_buffer_config buffers = {.count = BUFFER_COUNT,
                                        .size = BUFFER_FRAMES * FRAME_BYTES};
    const struct { uint16_t gain, reserved; } master = {FULL_GAIN, 0};

    if (player.handle)
        return 0;
    player.device.list[0].value = device;
    player.tuning.count = device == DEVICE_SPEAKER;
    if (open_chain(&player, &media, &buffers))
        return -EIO;
    /* Without its resistance values the protection must not run. A call has set them. */
    if (set_converter(&player, TAG_CONVERTER, 24) || (!in_call() && protect_speakers(&player)) ||
        send_param(&player, tagged(&player, TAG_STREAM_VOLUME, 0), PARAM_MASTER_GAIN, &master,
                   sizeof(master), "volume") ||
        start_chain(&player)) {
        close_chain(&player);
        return -EIO;
    }
    return 0;
}

void stop_player(void) {
    if (!player.handle)
        return;
    if (!in_call()) /* A call needs the feedback itself. */
        close_sense();
    close_chain(&player);
}

int play(void *data, size_t size) {
    size_t sent = size;

    return check(agm_session_write(player.handle, data, &sent), player.name, "writing");
}

static int play_tone(double hertz, double seconds, double level) {
    const double peak = pow(10, level / 20) * 32767;
    const long total = (long)(seconds * RATE), ramp = RATE / 10;
    int16_t data[BUFFER_FRAMES * CHANNELS];
    struct timespec tail = {0, BUFFER_COUNT * 20 * 1000000L};
    int result = 0;

    if (start_player(DEVICE_SPEAKER))
        return 1;
    if (open_sense())
        fprintf(stderr, "playing without speaker feedback\n");
    for (long at = 0; at < total && !stopping && !result; at += BUFFER_FRAMES) {
        for (int i = 0; i < BUFFER_FRAMES; i++) {
            long here = at + i, left = total - here;
            double fade = here < ramp ? (double)here / ramp : 1;

            if (left < ramp)
                fade = left > 0 ? (double)left / ramp : 0;
            data[i * 2] = data[i * 2 + 1] =
                (int16_t)lrint(peak * fade * sin(2 * M_PI * hertz * here / RATE));
        }
        result = play(data, sizeof(data));
    }
    nanosleep(&tail, NULL);
    stop_player();
    return result ? 1 : 0;
}

/* The writer (PulseAudio) runs at the speed this side reads. The speaker chain
 * is only up while there is sound, so the amplifiers can sleep. During a call nothing is
 * read, so apps pause. The ringing tone sets the pace here while it plays. */
static int serve(const char *path, const char *calls, const char *microphone) {
    static uint8_t data[BUFFER_FRAMES * FRAME_BYTES];
    size_t have = 0;
    struct stat owner;
    int fifo = open(path, O_RDWR | O_NONBLOCK | O_CLOEXEC);

    if (fifo < 0 || fstat(fifo, &owner))
        return check(errno, path, "opening") != 0;
    fcntl(fifo, F_SETPIPE_SZ, BUFFER_COUNT * (int)sizeof(data));
    if (calls)
        open_calls(calls, owner.st_uid, owner.st_gid);
    if (microphone)
        open_recordings(microphone, owner.st_uid, owner.st_gid);
    while (!stopping) {
        const bool calling = in_call();
        struct pollfd wait[1 + CALL_WAITS + RECORDING_WAITS] = {{calling ? -1 : fifo, POLLIN, 0}};
        int ready;
        ssize_t got;

        if (ringing())
            ring();
        watch_calls(wait + 1);
        watch_recordings(wait + 1 + CALL_WAITS);
        ready = poll(wait, 1 + CALL_WAITS + RECORDING_WAITS,
                     ringing() ? 0 : player.handle ? IDLE_MS : -1);
        if (ready < 0 && errno != EINTR)
            break;
        if (ready == 0 && !calling) {
            stop_player();
            have = 0;
        }
        if (ready <= 0)
            continue;
        serve_calls(wait + 1);
        serve_recordings(wait + 1 + CALL_WAITS);
        if (calling && !in_call()) {
            /* What waits here is from before the call, such as the end of the ringing. */
            for (int i = 0; i < BUFFER_COUNT && read(fifo, data, sizeof(data)) > 0; i++)
                ;
            have = 0;
        }
        if (in_call() || !wait[0].revents)
            continue;
        got = read(fifo, data + have, sizeof(data) - have);
        if (got <= 0)
            continue;
        have += got;
        if (have < sizeof(data))
            continue;
        have = 0;
        /* Music can be loud, so never play it without speaker feedback. */
        if (!player.handle && (start_player(DEVICE_SPEAKER) || open_sense())) {
            stop_player();
            sleep(1);
            continue;
        }
        if (play(data, sizeof(data)))
            stop_player();
    }
    close_recordings();
    close_calls();
    stop_player();
    close(fifo);
    return 0;
}

static int usage(void) {
    fprintf(stderr, "usage: tabula-speaker --tone HZ [--seconds N] [--level DB] "
                    "[--volume 0-15] [--sense FILE]\n"
                    "       tabula-speaker --fifo PATH [--calls SOCKET] [--microphone SOCKET] "
                    "[--volume 0-15]\n"
                    "       tabula-speaker --list\n");
    return 2;
}

int main(int argc, char **argv) {
    const char *fifo = NULL, *calls = NULL, *microphone = NULL, *sense_path = NULL;
    double hertz = 0, seconds = 2, level = -50;
    long volume = VOLUME_MAX;
    bool list = false;
    struct sigaction action = {.sa_handler = on_signal};
    int result;

    for (int i = 1; i < argc; i++) {
        const char *value = i + 1 < argc ? argv[i + 1] : NULL;

        if (!strcmp(argv[i], "--list")) {
            list = true;
            continue;
        }
        if (!value)
            return usage();
        if (!strcmp(argv[i], "--tone"))
            hertz = atof(value);
        else if (!strcmp(argv[i], "--seconds"))
            seconds = atof(value);
        else if (!strcmp(argv[i], "--level"))
            level = atof(value);
        else if (!strcmp(argv[i], "--volume"))
            volume = atol(value);
        else if (!strcmp(argv[i], "--fifo"))
            fifo = value;
        else if (!strcmp(argv[i], "--calls"))
            calls = value;
        else if (!strcmp(argv[i], "--microphone"))
            microphone = value;
        else if (!strcmp(argv[i], "--sense"))
            sense_path = value;
        else
            return usage();
        i++;
    }
    /* Tests stay quiet: a loud pure tone is what harms small speakers. */
    if (!list && !fifo &&
        !(hertz >= 200 && hertz <= 8000 && seconds > 0 && seconds <= 10 &&
          level >= -90 && level <= -20))
        return usage();
    if (volume < 0 || volume > VOLUME_MAX || (sense_path && (fifo || list)) ||
        ((calls || microphone) && !fifo))
        return usage();
    player.level.list[0].value = VOLUME_MAX - volume;
    if (sense_path && !(sense_file = fopen(sense_path, "wb")))
        return check(errno, sense_path, "opening") != 0;
    sigaction(SIGINT, &action, NULL);
    sigaction(SIGTERM, &action, NULL);
    signal(SIGPIPE, SIG_IGN);

    if (check(agm_init(), "audio library", "starting"))
        return 1;
    if (list) {
        result = find_link(NULL) != 0;
    } else if (find_link(&player) || find_link(&sense)) {
        result = 1;
    } else {
        read_resistance();
        result = choose_speakers() ? 1
                 : fifo ? serve(fifo, calls, microphone) : play_tone(hertz, seconds, level);
    }
    agm_deinit();
    if (sense_file)
        fclose(sense_file);
    return result;
}
