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
 *   tabula-speaker --fifo PATH      48 kHz, stereo, 16-bit samples
 *   tabula-speaker --list           show what the sound card offers
 */
#include <errno.h>
#include <fcntl.h>
#include <math.h>
#include <poll.h>
#include <pthread.h>
#include <signal.h>
#include <stdbool.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <unistd.h>

#include <agm/agm_api.h>
#include <tinyalsa/asoundlib.h>

#define RATE 48000
#define CHANNELS 2
#define FRAME_BYTES (CHANNELS * 2)
#define BUFFER_FRAMES 960 /* 20 ms */
#define BUFFER_COUNT 4
#define IDLE_MS 3000

#define PLAY_SESSION 100
#define SENSE_SESSION 101
#define PLAY_BACKEND "MI2S-LPAIF-RX-SECONDARY"
#define SENSE_BACKEND "MI2S-LPAIF-TX-SECONDARY"

/* Keys and values from the phone's own calibration database. */
#define KEY_STREAM_RX 0xa1000000
#define KEY_DEVICE_RX 0xa2000000
#define KEY_DEVICE_TX 0xa3000000
#define KEY_VOLUME 0xa4000000
#define KEY_INSTANCE 0xab000000
#define KEY_DEVICE_PP_RX 0xac000000
#define KEY_STREAM_TX 0xb1000000
#define KEY_SPEAKER_TUNING 0xef000000
#define STREAM_DEEP_BUFFER 0xa1000001
#define DEVICE_SPEAKER 0xa2000001
#define DEVICE_PP_MUSIC 0xac000002
#define DEVICE_SPEAKER_SENSE 0xa3000009
#define STREAM_RAW_RECORD 0xb1000009
#define TUNING_NORMAL 0

#define TAG_STREAM_VOLUME 0xc0000007
#define TAG_DEVICE_CONVERTER 0xc0000019
#define TAG_PROTECTION 0xc000010a
#define PARAM_CONVERTER_FORMAT 0x08001024
#define PARAM_MASTER_GAIN 0x08001035
#define PARAM_PROTECTION_COMMAND 0x1800b921
#define PROTECTION_MODULE 0x1700b911

/* The calibration counts volume backwards: step 0 is full volume and step 15 is
 * muted. Everywhere else here, 0 is muted and VOLUME_MAX is full volume. */
#define VOLUME_MAX 15

/* The range the driver accepts for this phone, in milliohms. */
#define RESISTANCE_MIN 5000
#define RESISTANCE_MAX 8000
#define RESISTANCE_DEFAULT 6000

struct key { uint32_t key, value; };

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
static uint32_t play_backend, sense_backend;
static FILE *sense_file;
static pthread_t sense_reader;
static volatile bool sense_reading;
static int resistance[CHANNELS] = {RESISTANCE_DEFAULT, RESISTANCE_DEFAULT};

static void on_signal(int number) {
    (void)number;
    stopping = 1;
}

static int check(int result, const char *step) {
    if (result)
        fprintf(stderr, "tabula-speaker: %s failed (%d)\n", step, result);
    return result;
}

/* Layout: number of graph keys, keys, number of calibration keys, keys,
 * property id, number of properties. */
static size_t metadata(uint32_t *out, const struct key *graph, uint32_t graphs,
                       const struct key *cal, uint32_t cals) {
    uint32_t *at = out;

    *at++ = graphs;
    memcpy(at, graph, graphs * sizeof(*graph));
    at += graphs * 2;
    *at++ = cals;
    if (cals)
        memcpy(at, cal, cals * sizeof(*cal));
    at += cals * 2;
    *at++ = 0;
    *at++ = 0;
    return (size_t)(at - out) * sizeof(*out);
}

static int find_backends(bool list) {
    struct aif_info *all;
    size_t count = 0;
    bool play = false, sense = false;

    if (check(agm_get_aif_info_list(NULL, &count), "listing backends") || !count)
        return -ENODEV;
    all = calloc(count, sizeof(*all));
    if (!all)
        return -ENOMEM;
    if (check(agm_get_aif_info_list(all, &count), "listing backends")) {
        free(all);
        return -ENODEV;
    }
    for (size_t i = 0; i < count; i++) {
        if (list)
            printf("%zu %s\n", i, all[i].aif_name);
        if (!strcmp(all[i].aif_name, PLAY_BACKEND)) {
            play_backend = i;
            play = true;
        } else if (!strcmp(all[i].aif_name, SENSE_BACKEND)) {
            sense_backend = i;
            sense = true;
        }
    }
    free(all);
    if (!play || !sense) {
        fprintf(stderr, "tabula-speaker: the sound card has no speaker link\n");
        return -ENODEV;
    }
    return 0;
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

static int set_control(struct mixer *mixer, const char *name, const char *text,
                       int number) {
    struct mixer_ctl *control = mixer_get_ctl_by_name(mixer, name);

    if (!control) {
        fprintf(stderr, "tabula-speaker: no control named %s\n", name);
        return -ENOENT;
    }
    return check(text ? mixer_ctl_set_enum_by_string(control, text)
                      : mixer_ctl_set_value(control, 0, number),
                 name);
}

static int choose_speakers(int card) {
    struct mixer *mixer = mixer_open(card);
    int result;

    if (!mixer)
        return check(-ENODEV, "opening the mixer");
    result = set_control(mixer, "TFA_CHIP_SELECTOR", NULL, 3);
    if (!result)
        result = set_control(mixer, "TFA Profile", "speaker", 0);
    mixer_close(mixer);
    return result;
}

static uint32_t tagged_instance(uint32_t tag, uint32_t module) {
    struct tag_list *list;
    uint32_t found = 0;
    size_t size = 0;
    uint8_t *at, *end;

    if (agm_session_aif_get_tag_module_info(PLAY_SESSION, play_backend, NULL, &size) ||
        size < sizeof(*list))
        return 0;
    list = calloc(1, size);
    if (!list)
        return 0;
    if (!agm_session_aif_get_tag_module_info(PLAY_SESSION, play_backend, list, &size)) {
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

static int send_param(uint32_t tag, uint32_t module, uint32_t param,
                      const void *data, uint32_t size, const char *step) {
    uint8_t buffer[128] __attribute__((aligned(8))) = {0};
    struct param_header *header = (struct param_header *)buffer;
    size_t total = (sizeof(*header) + size + 7) & ~(size_t)7;

    header->instance = tagged_instance(tag, module);
    if (!header->instance || total > sizeof(buffer))
        return check(-ENOENT, step);
    header->param = param;
    header->size = size;
    memcpy(buffer + sizeof(*header), data, size);
    return check(agm_session_aif_set_params(PLAY_SESSION, play_backend, buffer, total),
                 step);
}

static int protect_speakers(void) {
    /* Speaker protection command: set the resistance of both speakers. */
    uint8_t command[12] = {0x00, 0x81, 0x05};

    for (int i = 0; i < CHANNELS; i++) {
        uint32_t value = (uint32_t)((uint64_t)resistance[i] * 65536 / 1000);

        command[3 + i * 3] = value >> 16;
        command[4 + i * 3] = value >> 8;
        command[5 + i * 3] = value;
    }
    return send_param(TAG_PROTECTION, PROTECTION_MODULE, PARAM_PROTECTION_COMMAND,
                      command, sizeof(command), "speaker protection");
}

static int set_converter(void) {
    struct { int32_t rate; int16_t bits, channels; uint16_t map[CHANNELS]; } format =
        {RATE, 24, CHANNELS, {1, 2}};

    return send_param(TAG_DEVICE_CONVERTER, 0, PARAM_CONVERTER_FORMAT, &format,
                      sizeof(format), "converter format");
}

static int set_gain(double gain) {
    struct { uint16_t gain, reserved; } master = {(uint16_t)(gain * 8192), 0};

    return send_param(TAG_STREAM_VOLUME, 0, PARAM_MASTER_GAIN, &master,
                      sizeof(master), "volume");
}

/* Runs beside the player, which is busy writing. */
static void *read_sense(void *handle) {
    static int32_t data[BUFFER_FRAMES * CHANNELS];

    while (sense_reading) {
        size_t got = sizeof(data);

        if (check(agm_session_read(*(uint64_t *)handle, data, &got), "sense reading"))
            break;
        fwrite(data, 1, got, sense_file);
    }
    return NULL;
}

static uint64_t open_sense(void) {
    uint32_t data[16];
    const struct key device[] = {{KEY_DEVICE_TX, DEVICE_SPEAKER_SENSE}};
    const struct key stream[] = {{KEY_STREAM_TX, STREAM_RAW_RECORD}};
    const struct key level[] = {{KEY_VOLUME, 0}};
    const enum agm_session_mode mode =
        sense_file ? AGM_SESSION_DEFAULT : AGM_SESSION_NO_HOST;
    struct agm_media_config media = {RATE, CHANNELS, AGM_FORMAT_PCM_S32_LE,
                                     AGM_DATA_FORMAT_FIXED_POINT};
    struct agm_session_config config = {.dir = TX, .sess_mode = mode,
                                        .data_mode = AGM_DATA_BLOCKING};
    struct agm_buffer_config buffers = {0};
    static uint64_t handle;
    size_t size;

    handle = 0;
    if (sense_file) {
        config.start_threshold = 1;
        buffers.count = BUFFER_COUNT;
        buffers.size = BUFFER_FRAMES * CHANNELS * sizeof(int32_t);
        size = metadata(data, stream, 1, level, 1);
        if (check(agm_session_set_metadata(SENSE_SESSION, size, (uint8_t *)data),
                  "sense stream keys"))
            return 0;
    }
    size = metadata(data, device, 1, NULL, 0);
    if (check(agm_aif_set_media_config(sense_backend, &media), "sense format") ||
        check(agm_aif_set_metadata(sense_backend, size, (uint8_t *)data), "sense keys") ||
        check(agm_session_aif_connect(SENSE_SESSION, sense_backend, true), "sense link"))
        return 0;
    if (check(agm_session_open(SENSE_SESSION, mode, &handle), "sense open")) {
        agm_session_aif_connect(SENSE_SESSION, sense_backend, false);
        return 0;
    }
    if (check(agm_session_set_config(handle, &config, &media, &buffers), "sense setup") ||
        check(agm_session_prepare(handle), "sense prepare") ||
        check(agm_session_start(handle), "sense start")) {
        agm_session_close(handle);
        agm_session_aif_connect(SENSE_SESSION, sense_backend, false);
        return 0;
    }
    if (sense_file) {
        sense_reading = true;
        if (pthread_create(&sense_reader, NULL, read_sense, &handle))
            sense_reading = false;
    }
    return handle;
}

static void close_sense(uint64_t handle) {
    if (!handle)
        return;
    if (sense_reading) {
        sense_reading = false;
        pthread_join(sense_reader, NULL);
    }
    agm_session_stop(handle);
    agm_session_close(handle);
    agm_session_aif_connect(SENSE_SESSION, sense_backend, false);
}

static void close_play(uint64_t handle) {
    agm_session_stop(handle);
    agm_session_close(handle);
    agm_session_aif_connect(PLAY_SESSION, play_backend, false);
}

static uint64_t open_play(uint32_t volume, double gain) {
    uint32_t data[32];
    const struct key device[] = {{KEY_DEVICE_RX, DEVICE_SPEAKER},
                                 {KEY_DEVICE_PP_RX, DEVICE_PP_MUSIC}};
    /* Without this key the protection gets generic values, not the phone's. */
    const struct key tuning[] = {{KEY_SPEAKER_TUNING, TUNING_NORMAL}};
    const struct key stream[] = {{KEY_STREAM_RX, STREAM_DEEP_BUFFER}, {KEY_INSTANCE, 1}};
    const struct key level[] = {{KEY_VOLUME, VOLUME_MAX - volume}};
    struct agm_media_config link = {RATE, CHANNELS, AGM_FORMAT_PCM_S24_LE,
                                    AGM_DATA_FORMAT_FIXED_POINT};
    struct agm_media_config media = {RATE, CHANNELS, AGM_FORMAT_PCM_S16_LE,
                                     AGM_DATA_FORMAT_FIXED_POINT};
    struct agm_buffer_config buffers = {.count = BUFFER_COUNT,
                                        .size = BUFFER_FRAMES * FRAME_BYTES};
    struct agm_session_config config = {.dir = RX, .sess_mode = AGM_SESSION_DEFAULT,
                                        .data_mode = AGM_DATA_BLOCKING};
    uint64_t handle = 0;
    size_t size;

    config.start_threshold = buffers.size;
    size = metadata(data, device, 2, tuning, 1);
    if (check(agm_aif_set_media_config(play_backend, &link), "speaker format") ||
        check(agm_aif_set_metadata(play_backend, size, (uint8_t *)data), "speaker keys"))
        return 0;
    size = metadata(data, stream, 2, level, 1);
    if (check(agm_session_set_metadata(PLAY_SESSION, size, (uint8_t *)data), "stream keys") ||
        check(agm_session_aif_connect(PLAY_SESSION, play_backend, true), "speaker link"))
        return 0;
    if (check(agm_session_open(PLAY_SESSION, AGM_SESSION_DEFAULT, &handle), "opening")) {
        agm_session_aif_connect(PLAY_SESSION, play_backend, false);
        return 0;
    }
    /* Without its resistance values the protection must not run. */
    if (check(agm_session_set_config(handle, &config, &media, &buffers), "setup") ||
        set_converter() || protect_speakers() || set_gain(gain) ||
        check(agm_session_prepare(handle), "prepare") ||
        check(agm_session_start(handle), "start")) {
        agm_session_close(handle);
        agm_session_aif_connect(PLAY_SESSION, play_backend, false);
        return 0;
    }
    return handle;
}

static int write_all(uint64_t handle, void *data, size_t size) {
    size_t sent = size;

    return agm_session_write(handle, data, &sent);
}

static int play_tone(double hertz, double seconds, double level, uint32_t volume) {
    const double peak = pow(10, level / 20) * 32767;
    const long total = (long)(seconds * RATE), ramp = RATE / 10;
    int16_t data[BUFFER_FRAMES * CHANNELS];
    struct timespec tail = {0, BUFFER_COUNT * 20 * 1000000L};
    uint64_t play = open_play(volume, 1.0), sense;
    int result = 0;

    if (!play)
        return 1;
    sense = open_sense();
    if (!sense)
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
        result = check(write_all(play, data, sizeof(data)), "writing");
    }
    nanosleep(&tail, NULL);
    close_sense(sense);
    close_play(play);
    return result ? 1 : 0;
}

/* The writer (PulseAudio) runs at the speed this side reads. The speaker chain
 * is only up while there is sound, so the amplifiers can sleep. */
static int serve_fifo(const char *path, uint32_t volume) {
    static uint8_t data[BUFFER_FRAMES * FRAME_BYTES];
    size_t have = 0;
    uint64_t play = 0, sense = 0;
    int fifo = open(path, O_RDWR | O_NONBLOCK | O_CLOEXEC);

    if (fifo < 0)
        return check(errno, path) != 0;
    fcntl(fifo, F_SETPIPE_SZ, 4 * (int)sizeof(data));
    while (!stopping) {
        struct pollfd wait = {fifo, POLLIN, 0};
        int ready = poll(&wait, 1, play ? IDLE_MS : -1);
        ssize_t got;

        if (ready < 0 && errno != EINTR)
            break;
        if (ready == 0) {
            close_sense(sense);
            close_play(play);
            play = sense = 0;
            have = 0;
        }
        if (ready <= 0)
            continue;
        got = read(fifo, data + have, sizeof(data) - have);
        if (got <= 0)
            continue;
        have += got;
        if (have < sizeof(data))
            continue;
        have = 0;
        if (!play) {
            play = open_play(volume, 1.0);
            if (!play) {
                sleep(1);
                continue;
            }
            /* Music can be loud, so never play it without speaker feedback. */
            sense = open_sense();
            if (!sense) {
                close_play(play);
                play = 0;
                sleep(1);
                continue;
            }
        }
        if (check(write_all(play, data, sizeof(data)), "writing")) {
            close_sense(sense);
            close_play(play);
            play = sense = 0;
        }
    }
    if (play) {
        close_sense(sense);
        close_play(play);
    }
    close(fifo);
    return 0;
}

static int usage(void) {
    fprintf(stderr, "usage: tabula-speaker --tone HZ [--seconds N] [--level DB] "
                    "[--volume 0-15] [--sense FILE]\n"
                    "       tabula-speaker --fifo PATH [--volume 0-15]\n"
                    "       tabula-speaker --list\n");
    return 2;
}

int main(int argc, char **argv) {
    const char *fifo = NULL, *sense_path = NULL;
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
    if (volume < 0 || volume > VOLUME_MAX || (sense_path && (fifo || list)))
        return usage();
    if (sense_path && !(sense_file = fopen(sense_path, "wb")))
        return check(errno, sense_path) != 0;
    sigaction(SIGINT, &action, NULL);
    sigaction(SIGTERM, &action, NULL);
    signal(SIGPIPE, SIG_IGN);

    if (check(agm_init(), "starting the audio library"))
        return 1;
    result = find_backends(list) ? 1 : 0;
    if (!result && !list) {
        read_resistance();
        result = choose_speakers(0) ? 1 : 0;
    }
    if (!result && !list)
        result = fifo ? serve_fifo(fifo, volume) : play_tone(hertz, seconds, level, volume);
    agm_deinit();
    if (sense_file)
        fclose(sense_file);
    return result;
}
