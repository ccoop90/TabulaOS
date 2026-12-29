/*
 * Loaded into ModemManager with LD_PRELOAD on the OnePlus 12.
 *
 * This modem announces an incoming call with a state that libqmi 1.35 does not
 * know ("pre-alerting"), and ModemManager 1.23 aborts when it meets an unknown
 * state. So such a call keeps the state it had. A new one is treated as what it is:
 * a call that comes in, or one that goes out.
 *
 * Each change is written to ModemManager's log, without the other party's number.
 */
#define _GNU_SOURCE
#include <dlfcn.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>

/* From libqmi's qmi-enums-voice.h */
enum { GOING_OUT = 1, COMING_IN = 2, DISCONNECTING = 8, ENDED = 9, LAST_KNOWN = 10 };
enum { OUTGOING = 1, INCOMING = 2 };

/* The public part of GLib's GArray. */
struct list {
    void *data;
    unsigned int length;
};

/* QmiIndicationVoiceAllCallStatusOutputCallInformationCall and
 * QmiMessageVoiceGetAllCallInfoOutputCallInformationCall */
struct call {
    uint8_t id;
    int state, type, direction, mode, multiparty, line;
};

typedef int get_calls(void *output, struct list **calls, void **error);

static void translate(struct list *calls) {
    static uint8_t reported[256], states[256];
    uint8_t listed[256] = {0};

    for (unsigned int i = 0; i < calls->length; i++) {
        struct call *call = (struct call *)calls->data + i;
        int state = call->state;
        if (state < GOING_OUT || state > LAST_KNOWN) {
            call->state = states[call->id]              ? states[call->id]
                          : call->direction == INCOMING ? COMING_IN
                          : call->direction == OUTGOING ? GOING_OUT
                                                        : ENDED;
        }
        if (reported[call->id] != (uint8_t)state) {
            fprintf(stderr, "call-states: call %d, %s, type %d, mode %d: state %d", call->id,
                    call->direction == INCOMING   ? "incoming"
                    : call->direction == OUTGOING ? "outgoing"
                                                  : "unknown direction",
                    call->type, call->mode, state);
            fprintf(stderr, call->state == state ? "\n" : ", taken as %d\n", call->state);
        }
        listed[call->id] = 1;
        reported[call->id] = (uint8_t)state;
        states[call->id] = (uint8_t)call->state;
    }
    /* The modem uses the number of a call that ended again. */
    for (int id = 0; id < 256; id++) {
        if (!listed[id] || states[id] == DISCONNECTING || states[id] == ENDED) {
            states[id] = 0;
        }
        if (!listed[id]) {
            reported[id] = 0;
        }
    }
}

static int get(const char *name, get_calls **real, void *output, struct list **calls,
               void **error) {
    if (*real == NULL) {
        *real = (get_calls *)dlsym(RTLD_NEXT, name);
        if (*real == NULL) {
            return 0;
        }
    }
    int found = (*real)(output, calls, error);
    if (found && calls != NULL && *calls != NULL) {
        translate(*calls);
    }
    return found;
}

int qmi_indication_voice_all_call_status_output_get_call_information(void *output,
                                                                     struct list **calls,
                                                                     void **error) {
    static get_calls *real;
    return get(__func__, &real, output, calls, error);
}

int qmi_message_voice_get_all_call_info_output_get_call_information(void *output,
                                                                    struct list **calls,
                                                                    void **error) {
    static get_calls *real;
    return get(__func__, &real, output, calls, error);
}
