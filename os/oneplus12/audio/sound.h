/* What the player (speaker.c) and phone calls (call.c) share. */
#ifndef TABULA_SOUND_H
#define TABULA_SOUND_H

#include <poll.h>
#include <stdbool.h>
#include <stdint.h>
#include <sys/types.h>

#include <agm/agm_api.h>
#include <tinyalsa/asoundlib.h>

#define RATE 48000
#define CHANNELS 2
#define BUFFER_FRAMES 960 /* 20 ms */

/* The sound card's link to the amplifiers of the earpiece and the loudspeakers. */
#define AMPLIFIERS "MI2S-LPAIF-RX-SECONDARY"

/* Keys and values from the phone's own calibration database. */
#define KEY_DEVICE_RX 0xa2000000
#define KEY_DEVICE_TX 0xa3000000
#define KEY_DEVICE_PP_RX 0xac000000
#define DEVICE_SPEAKER 0xa2000001
/* Without this key the protection gets generic values, not the phone's. */
#define KEY_SPEAKER_TUNING 0xef000000
#define TUNING_NORMAL 0

#define TAG_CONVERTER 0xc0000019

struct keys {
    uint32_t count;
    struct { uint32_t key, value; } list[3];
};

/* The modules on the audio processor (ADSP) between some sound and one of the sound
 * card's links. */
struct chain {
    const char *name, *link_name;
    uint32_t session;
    enum direction direction;
    enum agm_media_format format; /* on the link */
    struct keys device, tuning;   /* choose the link's modules, and their calibration */
    struct keys stream, level;    /* the same for the sound */
    uint32_t link;
    uint64_t handle; /* 0 while closed */
    bool started;
};

int check(int result, const char *name, const char *step);
int find_link(struct chain *chain);
/* Without media and buffers, the audio processor has both ends of the sound. */
int open_chain(struct chain *chain, struct agm_media_config *media,
               struct agm_buffer_config *buffers);
int start_chain(struct chain *chain);
void stop_chain(struct chain *chain);
void close_chain(struct chain *chain);

/* A setting goes to one module. Tags name a module's purpose in the calibration. */
int send_param(struct chain *chain, uint32_t instance, uint32_t param, const void *data,
               uint32_t size, const char *step);
uint32_t tagged(struct chain *chain, uint32_t tag, uint32_t module);
int set_converter(struct chain *chain, uint32_t tag);
/* The value is a number, or the name of a choice. */
int set_control(struct mixer *mixer, const char *name, const char *value);

/* The loudspeakers' protection needs their resistance before a chain starts, and the
 * amplifiers' own readings as soon as it runs. */
int protect_speakers(struct chain *chain);
int open_sense(void);
void close_sense(void);

/* Plays sound from this program, BUFFER_FRAMES of 16-bit samples each time. During a call
 * it is mixed with the voice, so it has to go to the same device. */
int start_player(uint32_t device); /* does nothing if it already runs */
int play(void *data, size_t size);
void stop_player(void);

/* Phone calls, asked for over a socket that only this user may use. */
#define CALL_WAITS 3
int open_calls(const char *path, uid_t user, gid_t group);
void watch_calls(struct pollfd wait[CALL_WAITS]);
void serve_calls(const struct pollfd wait[CALL_WAITS]);
bool in_call(void);
bool ringing(void);
void ring(void);
void close_calls(void);

#endif
