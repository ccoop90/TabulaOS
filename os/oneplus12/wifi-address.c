/*
 * Tells the Wi-Fi driver the phone's Wi-Fi address.
 *
 * The driver asks the cellular modem for it, and waits 11 seconds if nothing
 * answers. TabulaOS starts the modem only after Wi-Fi, so this program registers as
 * the modem's device management service (DMS) and answers that one question with the
 * address the installer saved. Messages use Qualcomm's QMI format.
 */
#include <endian.h>
#include <linux/qrtr.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <sys/socket.h>

#define SERVICE 2
#define VERSION 1
#define GET_ADDRESS 0x5c
#define REQUEST 0
#define RESPONSE 2
#define HEADER_SIZE 7
#define NOT_SUPPORTED 57

/* The Wi-Fi driver reads the same file if this program is not running. */
static int read_address(const char *path, unsigned char *address) {
    FILE *file = fopen(path, "re");
    char line[128];
    int found = 0;
    while (file != NULL && !found && fgets(line, sizeof(line), file) != NULL) {
        found = sscanf(line, "Intf0MacAddress=%2hhx%2hhx%2hhx%2hhx%2hhx%2hhx",
                       &address[0], &address[1], &address[2], &address[3],
                       &address[4], &address[5]) == 6;
    }
    if (file != NULL) {
        fclose(file);
    }
    return found;
}

int main(int argc, char **argv) {
    unsigned char address[6];
    if (argc != 2 || !read_address(argv[1], address)) {
        fprintf(stderr, "wifi-address: no address in %s\n", argc == 2 ? argv[1] : "(no file)");
        return 1;
    }
    int service = socket(AF_QIPCRTR, SOCK_DGRAM | SOCK_CLOEXEC, 0);
    struct sockaddr_qrtr names;
    socklen_t size = sizeof(names);
    if (service < 0 || getsockname(service, (struct sockaddr *)&names, &size) != 0) {
        perror("wifi-address: message router");
        return 1;
    }
    names.sq_port = QRTR_PORT_CTRL;
    struct qrtr_ctrl_pkt announcement = {
        .cmd = htole32(QRTR_TYPE_NEW_SERVER),
        .server = {.service = htole32(SERVICE), .instance = htole32(VERSION)}};
    if (sendto(service, &announcement, sizeof(announcement), 0,
               (struct sockaddr *)&names, sizeof(names)) < 0) {
        perror("wifi-address: register");
        return 1;
    }
    for (;;) {
        unsigned char request[256];
        struct sockaddr_qrtr sender;
        size = sizeof(sender);
        ssize_t length = recvfrom(service, request, sizeof(request), 0,
                                  (struct sockaddr *)&sender, &size);
        if (length < 0) {
            perror("wifi-address: receive");
            return 1;
        }
        if (sender.sq_port == QRTR_PORT_CTRL || length < HEADER_SIZE
            || request[0] != REQUEST) {
            continue;
        }
        /* Header: type, transaction, message, length. Then the result, and the
         * address with its last byte first. */
        unsigned char reply[HEADER_SIZE + 17] = {
            RESPONSE, request[1], request[2], request[3], request[4], 17, 0,
            0x02, 4, 0, 0, 0, 0, 0,
            0x10, 7, 0, 6, address[5], address[4], address[3], address[2],
            address[1], address[0]};
        size_t reply_size = sizeof(reply);
        if (request[3] != GET_ADDRESS || request[4] != 0) {
            reply[5] = 7;
            reply[10] = 1;
            reply[12] = NOT_SUPPORTED;
            reply_size = HEADER_SIZE + 7;
        }
        if (sendto(service, reply, reply_size, 0, (struct sockaddr *)&sender,
                   sizeof(sender)) < 0) {
            perror("wifi-address: answer");
        }
    }
}
