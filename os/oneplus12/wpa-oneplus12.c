/*
 * Loaded into wpa_supplicant with LD_PRELOAD on the OnePlus 12.
 *
 * For a WPA3 login the Wi-Fi driver asks wpa_supplicant to exchange the
 * password, and names the kind of login in the processor's byte order.
 * wpa_supplicant 2.10 expects the reverse, silently ignores the request, and the
 * login times out. That request is the only place where it reads this attribute
 * as a single number, so turn it around there.
 */
#define _GNU_SOURCE
#include <arpa/inet.h>
#include <dlfcn.h>
#include <linux/netlink.h>
#include <linux/nl80211.h>
#include <stddef.h>
#include <stdint.h>

/* The first three bytes of every standard login kind, 00-0F-AC. */
#define STANDARD_SUITES 0x000fac00

uint32_t nla_get_u32(const struct nlattr *attribute) {
    static uint32_t (*get)(const struct nlattr *);
    if (get == NULL) {
        get = dlsym(RTLD_NEXT, "nla_get_u32");
        if (get == NULL) {
            return 0;
        }
    }
    uint32_t value = get(attribute);
    if ((attribute->nla_type & NLA_TYPE_MASK) == NL80211_ATTR_AKM_SUITES
        && (value & 0xffffff00) == STANDARD_SUITES) {
        return htonl(value);
    }
    return value;
}
