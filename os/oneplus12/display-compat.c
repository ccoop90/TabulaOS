#define CONFIG_QTI_ALTMODE_GLINK 1
#define CONFIG_MSM_MMRM 1

#include <linux/device.h>
#include <linux/err.h>
#include <linux/module.h>
#include <linux/notifier.h>
#include <linux/of.h>
#include <linux/soc/qcom/altmode-glink.h>
#include <linux/soc/qcom/msm_mmrm.h>
#include <linux/soc/qcom/wcd939x-i2c.h>
#include <linux/usb/dwc3-msm.h>

int wcd_usbss_switch_update(enum wcd_usbss_cable_types cable_type,
                            enum wcd_usbss_cable_status cable_status) {
    return 0;
}
EXPORT_SYMBOL(wcd_usbss_switch_update);

int wcd_usbss_reg_notifier(struct notifier_block *notifier,
                           struct device_node *node) {
    return 0;
}
EXPORT_SYMBOL(wcd_usbss_reg_notifier);

int wcd_usbss_unreg_notifier(struct notifier_block *notifier,
                             struct device_node *node) {
    return 0;
}
EXPORT_SYMBOL(wcd_usbss_unreg_notifier);

int dwc3_msm_set_dp_mode(struct device *device, bool connected, int lanes) {
    return 0;
}
EXPORT_SYMBOL(dwc3_msm_set_dp_mode);

int altmode_register_notifier(struct device *client_device,
                              void (*callback)(void *), void *private_data) {
    return -ENODEV;
}
EXPORT_SYMBOL(altmode_register_notifier);

int altmode_deregister_notifier(struct device *client_device, void *private_data) {
    return 0;
}
EXPORT_SYMBOL(altmode_deregister_notifier);

struct altmode_client *altmode_register_client(
        struct device *device, const struct altmode_client_data *client_data) {
    return ERR_PTR(-ENODEV);
}
EXPORT_SYMBOL(altmode_register_client);

int altmode_deregister_client(struct altmode_client *client) {
    return 0;
}
EXPORT_SYMBOL(altmode_deregister_client);

int altmode_send_data(struct altmode_client *client, void *data, size_t length) {
    return -ENODEV;
}
EXPORT_SYMBOL(altmode_send_data);

bool mmrm_client_check_scaling_supported(enum mmrm_client_type client_type,
                                        u32 client_domain) {
    return false;
}
EXPORT_SYMBOL(mmrm_client_check_scaling_supported);

struct mmrm_client *mmrm_client_register(struct mmrm_client_desc *description) {
    return NULL;
}
EXPORT_SYMBOL(mmrm_client_register);

int mmrm_client_deregister(struct mmrm_client *client) {
    return 0;
}
EXPORT_SYMBOL(mmrm_client_deregister);

int mmrm_client_set_value(struct mmrm_client *client,
                          struct mmrm_client_data *client_data,
                          unsigned long value) {
    return 0;
}
EXPORT_SYMBOL(mmrm_client_set_value);

MODULE_DESCRIPTION("TabulaOS DSI compatibility exports");
MODULE_LICENSE("GPL");
