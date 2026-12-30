/*
 * Moves internet packets between the modem and the phone, for one connection.
 *
 * The modem's data path carries the packets of all its connections, each with a small
 * header (QMAP) that names the connection. Those for the phone come in groups, and each
 * has a second header about its checksum (QMAP version 5). Android's kernel has a module
 * for this, and the kernel of TabulaOS does not. Here the phone's end is a tunnel, which
 * is an ordinary network device for all other programs.
 *
 * Usage: data-path MODEM TUNNEL CONNECTION PORT
 *   MODEM, TUNNEL  open files: a packet socket on the data path, and the tunnel
 *   CONNECTION     the connection's number on the data path
 *   PORT           Linux uses this port and those above it when a program here asks
 *                  something, and services have lower ones
 *
 * A mobile network can give the phone an address that everybody can reach. So nobody out
 * there may begin a conversation with the phone: see is_welcome.
 */
#include <errno.h>
#include <netinet/in.h>
#include <pthread.h>
#include <signal.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/prctl.h>
#include <sys/socket.h>
#include <unistd.h>

/* Flags with the size of the padding, the connection, and the length of the rest. */
#define HEADER 4
#define COMMAND 0x80
#define HAS_SECOND_HEADER 0x40
#define PADDING 0x3f
#define SECOND_HEADER 4
#define ABOUT_CHECKSUM 4 /* its first byte. The other kinds are about merged packets. */

#define IPV4_HEADER 20
#define IPV4_LENGTH 2
#define IPV6_HEADER 40
#define IPV6_LENGTH 4 /* without the header */
#define TCP_FLAGS 13
#define TCP_SYN 0x02
#define TCP_ACK 0x10

static int modem, tunnel;
static uint8_t connection;
static unsigned int first_port;

static void leave(const char *what, ssize_t result) {
    fprintf(stderr, "data-path: %s: %s\n", what, result ? strerror(errno) : "closed");
    exit(1);
}

static size_t number(const uint8_t *data) {
    return data[0] << 8 | data[1];
}

static bool may_begin(uint8_t protocol, const uint8_t *data, size_t size) {
    switch (protocol) {
    case IPPROTO_TCP: /* The first packet of a conversation is the only one without ACK. */
        return size > TCP_FLAGS && (data[TCP_FLAGS] & (TCP_SYN | TCP_ACK)) != TCP_SYN;
    case IPPROTO_UDP: /* The port that it is for */
        return size >= 4 && number(data + 2) >= first_port;
    default:
        return protocol == IPPROTO_ICMP || protocol == IPPROTO_ICMPV6;
    }
}

/* Answers are welcome, and others are not. */
static bool is_welcome(const uint8_t *packet, size_t size) {
    size_t at = IPV6_HEADER;
    uint8_t protocol;

    if (size >= IPV4_HEADER && packet[0] >> 4 == 4) {
        at = (packet[0] & 15) * 4;
        /* Without its first part, which has the ports, the rest of a packet is useless. */
        if ((packet[6] & 0x1f) || packet[7])
            return true;
        return at >= IPV4_HEADER && at < size && may_begin(packet[9], packet + at, size - at);
    }
    if (size < IPV6_HEADER || packet[0] >> 4 != 6)
        return false;
    protocol = packet[6];
    while (protocol == IPPROTO_HOPOPTS || protocol == IPPROTO_ROUTING ||
           protocol == IPPROTO_DSTOPTS || protocol == IPPROTO_FRAGMENT) {
        const bool fragment = protocol == IPPROTO_FRAGMENT;

        if (at + 8 > size)
            return false;
        if (fragment && (packet[at + 2] || packet[at + 3] & 0xf8))
            return true;
        protocol = packet[at];
        at += fragment ? 8 : (packet[at + 1] + 1) * 8;
    }
    return at < size && may_begin(protocol, packet + at, size - at);
}

/* The packet's length as its own header tells it, or 0 if not all of it has arrived. */
static size_t own_length(const uint8_t *packet, size_t size) {
    size_t length = 0;

    if (size >= IPV4_HEADER && packet[0] >> 4 == 4)
        length = number(packet + IPV4_LENGTH);
    else if (size >= IPV6_HEADER && packet[0] >> 4 == 6)
        length = IPV6_HEADER + number(packet + IPV6_LENGTH);
    return length <= size ? length : 0;
}

/* The kernel refuses damaged packets, and all of them until the tunnel is up. */
static void deliver(const uint8_t *packet, size_t size) {
    /* The kernel ignores what follows. Someone could hide the beginning of a conversation there. */
    size = own_length(packet, size);
    if (is_welcome(packet, size) && write(tunnel, packet, size) < 0 && errno == EBADFD)
        leave("tunnel", -1);
}

static void unpack(const uint8_t *data, size_t size) {
    while (size > HEADER) {
        const uint8_t flags = data[0];
        const size_t before = HEADER + (flags & COMMAND ? 0 : SECOND_HEADER);
        const size_t length = number(data + 2), padding = flags & PADDING;

        if (!length || before + length > size) /* The modem can send empty ones. */
            return;
        if (!(flags & COMMAND) && flags & HAS_SECOND_HEADER && data[1] == connection &&
            data[HEADER] == ABOUT_CHECKSUM && padding < length)
            deliver(data + before, length - padding);
        data += before + length;
        size -= before + length;
    }
}

static void *receive(void *unused) {
    static uint8_t data[1 << 16];

    for (;;) {
        const ssize_t size = recv(modem, data, sizeof(data), 0);

        if (size > 0)
            unpack(data, size);
        else if (!size || errno != EINTR)
            leave("modem", size);
    }
    return unused;
}

static void send_all(void) {
    static uint8_t data[HEADER + (1 << 16)];

    for (;;) {
        const ssize_t size = read(tunnel, data + HEADER, sizeof(data) - HEADER - 4);
        size_t length = size;

        if (size <= 0) {
            if (!size || errno != EINTR)
                leave("tunnel", size);
            continue;
        }
        while (length % 4)
            data[HEADER + length++] = 0;
        data[0] = length - size;
        data[1] = connection;
        data[2] = length >> 8;
        data[3] = length;
        /* When the modem has too much to do, a packet is lost, as on any network. */
        if (send(modem, data, HEADER + length, 0) < 0 && errno != ENOBUFS &&
            errno != EMSGSIZE && errno != EINTR)
            leave("modem", -1);
    }
}

int main(int argc, char **argv) {
    pthread_t receiver;

    if (argc != 5) {
        fprintf(stderr, "usage: data-path MODEM TUNNEL CONNECTION PORT\n");
        return 2;
    }
    modem = atoi(argv[1]);
    tunnel = atoi(argv[2]);
    connection = atoi(argv[3]);
    first_port = atoi(argv[4]);
    /* The connection is over when the modem service is. */
    if (prctl(PR_SET_PDEATHSIG, SIGTERM) || getppid() == 1 ||
        pthread_create(&receiver, NULL, receive, NULL))
        return 1;
    send_all();
}
