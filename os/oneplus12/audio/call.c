/*
 * Carries the sound of phone calls. The modem and the audio processor (ADSP) pass the
 * voices to each other by themselves. This builds the two chains between them and the
 * phone: one ends at the earpiece or the loudspeakers, the other begins at two of its
 * microphones.
 *
 * The call service connects to a socket and sends "earpiece" or "speaker", with
 * " muted" after it to silence the microphones. The answer is "ok" or "failed". After
 * "failed" the call may be silent, so the service then asks for what worked before. The
 * sound lasts as long as the connection, so the microphones never stay on without it.
 * Any program may send "louder" or "quieter" over a connection of its own. The answer is
 * the new volume in percent, or "no call".
 */
#define _GNU_SOURCE
#include <errno.h>
#include <stdio.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/un.h>
#include <unistd.h>

#include "sound.h"

/* The modem's name for its first voice line. */
#define VOICE_LINE 0x11c05000

/* Keys and values from the phone's own calibration database. */
#define KEY_STREAM_RX 0xa1000000
#define KEY_DEVICE_PP_TX 0xad000000
#define KEY_STREAM_PP_RX 0xaf000000
#define KEY_STREAM_TX 0xb1000000
#define KEY_VOICE_LINE 0xb3000000
#define STREAM_CALL_RX 0xa1000010
#define DEVICE_EARPIECE 0xa2000004
#define DEVICE_SPEAKER_MICS 0xa3000001
#define DEVICE_EARPIECE_MICS 0xa3000004
#define DEVICE_PP_CALL_RX 0xac000005
#define DEVICE_PP_TWO_MICS 0xad000009
#define STREAM_PP_CALL 0xaf000001
#define STREAM_CALL_TX 0xb1000007
#define VOICE_LINE_ANY 0xb3000001

#define TAG_MUTE 0xc0000007
#define TAG_CALL_CONVERTER 0xc0000011
#define TAG_CLICK_FILTER 0xc000003a
#define PARAM_MUTE 0x08001036
#define PARAM_CLICK_FILTER_MUTE 0x0800134f

/* The part of the audio processor that talks to the modem about calls. */
#define CALL_MANAGER 4
#define PARAM_VOICE_LINE 0x080011bc
#define PARAM_MICROPHONES 0x08001310
#define PARAM_CALIBRATION 0x0800116b
#define CALIBRATION_VOLUME 0x08001166
#define CALIBRATION_WIDE_BAND 0x08001167
#define CALIBRATION_BOOST 0x080011b6
/* The calibration counts backwards: step 0 is the loudest. */
#define VOLUME_MAX 9

static struct chain hear = {
    .name = "call",
    .link_name = AMPLIFIERS,
    .session = 102,
    .direction = RX,
    .format = AGM_FORMAT_PCM_S24_LE,
    .device = {2, {{KEY_DEVICE_RX, 0}, {KEY_DEVICE_PP_RX, DEVICE_PP_CALL_RX}}},
    .tuning = {0, {{KEY_SPEAKER_TUNING, TUNING_NORMAL}}},
    .stream = {3, {{KEY_STREAM_RX, STREAM_CALL_RX}, {KEY_VOICE_LINE, VOICE_LINE_ANY},
                   {KEY_STREAM_PP_RX, STREAM_PP_CALL}}},
};
static struct chain talk = {
    .name = "microphones",
    .link_name = "CODEC_DMA-LPAIF_RXTX-TX-3",
    .session = 103,
    .direction = TX,
    .format = AGM_FORMAT_PCM_S16_LE,
    .device = {2, {{KEY_DEVICE_TX, 0}, {KEY_DEVICE_PP_TX, DEVICE_PP_TWO_MICS}}},
    .stream = {2, {{KEY_STREAM_TX, STREAM_CALL_TX}, {KEY_VOICE_LINE, VOICE_LINE_ANY}}},
};

/* The way of the two microphones through the codec, and what these controls are at
 * without a call. */
static const struct { const char *name, *on, *off; } switches[] = {
    {"TX_AIF1_CAP Mixer DEC0", "1", "0"},
    {"TX DEC0 MUX", "SWR_MIC", "MSM_DMIC"},
    {"ADC1 MUX", "CH1_AMIC1", "CH1_AMIC1"},
    {"TX0 MODE", "ADC_LP", "ADC_INVALID"},
    {"ADC1 ChMap", "SWRM_TX2_CH1", "ZERO"},
    {"ADC1_MIXER Switch", "1", "0"},
    {"AMIC1_MIXER Switch", "1", "0"},
    {"ADC1 Volume", "6", "0"},
    {"TX_AIF1_CAP Mixer DEC1", "1", "0"},
    {"TX DEC1 MUX", "SWR_MIC", "MSM_DMIC"},
    {"ADC4 MUX", "CH4_AMIC5", "CH4_AMIC5"},
    {"TX3 MODE", "ADC_LP", "ADC_INVALID"},
    {"ADC4 ChMap", "SWRM_TX3_CH2", "ZERO"},
    {"ADC4_MIXER Switch", "1", "0"},
    {"AMIC5_MIXER Switch", "1", "0"},
    {"ADC4 Volume", "6", "0"},
};

static int listener = -1, holder = -1;
static bool on_speaker;
static int volume = 6;

bool in_call(void) {
    return hear.handle != 0;
}

/* The two microphones change places between the earpiece and the loudspeakers. */
static int set_route(bool call, bool speaker) {
    struct mixer *mixer = mixer_open(0);
    int result;

    if (!mixer)
        return check(-ENODEV, "sound card", "opening the mixer");
    result = set_control(mixer, "TFA_CHIP_SELECTOR", call && !speaker ? "1" : "3");
    result |= set_control(mixer, "TFA Profile", call && !speaker ? "receiver" : "speaker");
    for (size_t i = 0; i < sizeof(switches) / sizeof(switches[0]); i++)
        result |= set_control(mixer, switches[i].name, call ? switches[i].on : switches[i].off);
    result |= set_control(mixer, "TX SMIC MUX0",
                          !call ? "ZERO" : speaker ? "SWR_MIC9" : "SWR_MIC4");
    result |= set_control(mixer, "TX SMIC MUX1",
                          !call ? "ZERO" : speaker ? "SWR_MIC4" : "SWR_MIC9");
    mixer_close(mixer);
    return result;
}

static int set_mute(bool muted) {
    const uint32_t value = muted;

    return send_param(&talk, tagged(&talk, TAG_MUTE, 0), PARAM_MUTE, &value, sizeof(value), "mute");
}

static int set_volume(void) {
    const uint32_t values[] = {VOICE_LINE, 3, CALIBRATION_VOLUME, VOLUME_MAX - volume,
                               CALIBRATION_BOOST, 0, CALIBRATION_WIDE_BAND, 0};

    return send_param(&hear, CALL_MANAGER, PARAM_CALIBRATION, values, sizeof(values), "volume");
}

static void stop_call(void) {
    const uint32_t mute = 1;

    if (hear.started) {
        send_param(&hear, tagged(&hear, TAG_CLICK_FILTER, 0), PARAM_CLICK_FILTER_MUTE, &mute,
                   sizeof(mute), "ending without a click");
        usleep(1000);
    }
    close_sense();
    stop_chain(&hear);
    stop_chain(&talk);
    close_chain(&hear);
    close_chain(&talk);
    set_route(false, false);
}

static int start_call(bool speaker, bool muted) {
    const uint32_t line = VOICE_LINE, microphones[] = {VOICE_LINE, CHANNELS};

    stop_player();
    on_speaker = speaker;
    hear.device.list[0].value = speaker ? DEVICE_SPEAKER : DEVICE_EARPIECE;
    hear.tuning.count = speaker;
    talk.device.list[0].value = speaker ? DEVICE_SPEAKER_MICS : DEVICE_EARPIECE_MICS;
    if (set_route(true, speaker) || open_chain(&hear, NULL, NULL) ||
        open_chain(&talk, NULL, NULL) ||
        /* The voice line is for both chains, so both have to be open. */
        send_param(&hear, CALL_MANAGER, PARAM_VOICE_LINE, &line, sizeof(line), "voice line") ||
        send_param(&talk, CALL_MANAGER, PARAM_MICROPHONES, microphones, sizeof(microphones),
                   "number of microphones") ||
        set_converter(&hear, TAG_CALL_CONVERTER) || set_converter(&hear, TAG_CONVERTER) ||
        (speaker && protect_speakers(&hear)) || set_volume() || set_mute(muted) ||
        start_chain(&hear) || (speaker && open_sense()) || start_chain(&talk)) {
        stop_call();
        return -EIO;
    }
    fprintf(stderr, "call: sound is on, %s\n", speaker ? "loudspeakers" : "earpiece");
    return 0;
}

static bool obey(bool speaker, bool muted) {
    if (in_call() && speaker == on_speaker)
        return !set_mute(muted);
    if (in_call())
        stop_call();
    return !start_call(speaker, muted);
}

static bool receive(int client, char *text, size_t size) {
    ssize_t got = recv(client, text, size - 1, 0);

    text[got > 0 ? got : 0] = 0;
    return got > 0;
}

static bool answer_call(int client, const char *text) {
    static const char *const wishes[] = {"earpiece", "earpiece muted", "speaker", "speaker muted"};

    for (int i = 0; i < 4; i++) {
        if (!strcmp(text, wishes[i])) {
            const char *answer = obey(i / 2, i % 2) ? "ok" : "failed";

            send(client, answer, strlen(answer), MSG_NOSIGNAL);
            return true;
        }
    }
    return false;
}

static void answer_volume(int client, int step) {
    char answer[16] = "no call";

    if (in_call() && volume + step >= 0 && volume + step <= VOLUME_MAX) {
        volume += step;
        set_volume();
    }
    if (in_call())
        snprintf(answer, sizeof(answer), "%d", volume * 100 / VOLUME_MAX);
    send(client, answer, strlen(answer), MSG_NOSIGNAL);
}

static void hang_up(void) {
    if (holder < 0)
        return;
    close(holder);
    holder = -1;
    if (in_call()) {
        stop_call();
        fprintf(stderr, "call: sound is off\n");
    }
}

int open_calls(const char *path, uid_t user, gid_t group) {
    struct sockaddr_un address = {.sun_family = AF_UNIX};
    mode_t mask;
    int result;

    if (find_link(&hear) || find_link(&talk) || strlen(path) >= sizeof(address.sun_path))
        return check(-EINVAL, "calls", path);
    strcpy(address.sun_path, path);
    unlink(path);
    listener = socket(AF_UNIX, SOCK_SEQPACKET | SOCK_CLOEXEC, 0);
    mask = umask(0177);
    result = listener < 0 || bind(listener, (struct sockaddr *)&address, sizeof(address)) ||
             chown(path, user, group) || listen(listener, 4);
    umask(mask);
    if (result) {
        check(errno, "calls", path);
        close_calls();
    }
    return result;
}

void watch_calls(struct pollfd wait[2]) {
    wait[0] = (struct pollfd){listener, POLLIN, 0};
    wait[1] = (struct pollfd){holder, POLLIN, 0};
}

void serve_calls(const struct pollfd wait[2]) {
    const struct timeval patience = {.tv_sec = 1};
    char text[32];
    int client;

    if (wait[1].revents && (!receive(holder, text, sizeof(text)) || !answer_call(holder, text)))
        hang_up();
    if (!wait[0].revents)
        return;
    client = accept4(listener, NULL, NULL, SOCK_CLOEXEC);
    if (client < 0)
        return;
    setsockopt(client, SOL_SOCKET, SO_RCVTIMEO, &patience, sizeof(patience));
    if (receive(client, text, sizeof(text))) {
        if (!strcmp(text, "louder") || !strcmp(text, "quieter")) {
            answer_volume(client, *text == 'l' ? 1 : -1);
        } else if (answer_call(client, text)) {
            /* The call service started again, and this call goes on. */
            if (holder >= 0)
                close(holder);
            holder = client;
            return;
        }
    }
    close(client);
}

void close_calls(void) {
    hang_up();
    if (listener >= 0)
        close(listener);
    listener = -1;
}
