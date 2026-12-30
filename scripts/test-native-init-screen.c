/*
 * Checks when native-init.c lights and blanks the screen for calls and alarms.
 * cc -Wall -Wextra -o /tmp/test-screen scripts/test-native-init-screen.c && /tmp/test-screen
 */
#define _GNU_SOURCE
#include <assert.h>
#include <fcntl.h>
#include <stdarg.h>
#include <stdio.h>
#include <sys/ioctl.h>
#include <unistd.h>

#ifndef FOLDER
#define FOLDER "/tmp"
#endif
#define BRIGHTNESS FOLDER "/tabula-test-brightness"
#define ALERT_WAKE FOLDER "/tabula-test-wake-"
#define ALERT_REST FOLDER "/tabula-test-rest-"
#define CALL_WAKE ALERT_WAKE "call"
#define CALL_REST ALERT_REST "call"
#define ALARM_WAKE ALERT_WAKE "clock"
#define ALARM_REST ALERT_REST "clock"
static int fake_ioctl(int descriptor, unsigned long request, ...);
#define ioctl fake_ioctl
#define main init_main
#include "../os/oneplus12/native-init.c"
#undef main

static int grabbed;

static int fake_ioctl(int descriptor, unsigned long request, ...) {
    (void)descriptor;
    if (request == EVIOCGRAB) {
        va_list values;
        va_start(values, request);
        grabbed = va_arg(values, int);
        va_end(values);
    }
    return 0;
}

static void ask(const char *path) {
    int file = open(path, O_CREAT | O_WRONLY, 0600);
    assert(file >= 0);
    close(file);
}

int main(void) {
    ask(BRIGHTNESS);
    assert(write_text(BRIGHTNESS, "700\n"));

    /* A screen that is on stays on, whatever is asked. */
    ask(CALL_WAKE);
    follow_alerts(0, 0, false);
    ask(CALL_REST);
    follow_alerts(0, 0, false);
    assert(!screen_blanked() && access(CALL_WAKE, F_OK) != 0 && access(CALL_REST, F_OK) != 0);

    /* Blanked, lit by a call, and blanked again when it was missed. */
    toggle_screen(0);
    assert(screen_blanked() && grabbed);
    ask(CALL_WAKE);
    follow_alerts(0, 5, false);
    assert(!screen_blanked() && !grabbed);
    ask(CALL_REST);
    follow_alerts(0, 5, false);
    assert(screen_blanked() && grabbed);

    /* A call is missed while an alarm rings, and the other way round. */
    for (int first = 0; first < 2; first++) {
        ask(first ? CALL_WAKE : ALARM_WAKE);
        follow_alerts(0, 5, false);
        ask(first ? ALARM_WAKE : CALL_WAKE);
        follow_alerts(0, 5, false);
        ask(first ? ALARM_REST : CALL_REST);
        follow_alerts(0, 5, false);
        assert(!screen_blanked());
        ask(first ? CALL_REST : ALARM_REST);
        follow_alerts(0, 5, false);
        assert(screen_blanked());
    }

    /* The alarm was answered long ago and the screen blanked since: only the call counts. */
    ask(ALARM_WAKE);
    follow_alerts(0, 5, false);
    toggle_screen(0);
    follow_alerts(0, 5, true);
    ask(CALL_WAKE);
    follow_alerts(0, 5, false);
    assert(!screen_blanked());
    ask(CALL_REST);
    follow_alerts(0, 5, false);
    assert(screen_blanked());

    /* Someone touched it, so it stays on. */
    ask(CALL_WAKE);
    follow_alerts(0, 5, false);
    ask(CALL_REST);
    follow_alerts(0, 6, false);
    assert(!screen_blanked());

    /* The power button was used during the call, so the user decides. */
    toggle_screen(0);
    ask(CALL_WAKE);
    follow_alerts(0, 6, false);
    toggle_screen(0);
    toggle_screen(0);
    follow_alerts(0, 6, true);
    ask(CALL_REST);
    follow_alerts(0, 6, false);
    assert(!screen_blanked());
    char value[16];
    read_line(BRIGHTNESS, value, sizeof(value));
    assert(atoi(value) == 700);
    unlink(BRIGHTNESS);
    puts("screen: ok");
    return 0;
}
