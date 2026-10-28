// USB 描述符：复合设备，声音（接口 0–2）+ 摄像头（接口 3–4）。
#include <stdio.h>
#include <string.h>
#include "tusb.h"
#include "esp_mac.h"
#include "qatom.h"

#define EPNUM_AUDIO_OUT  0x01
#define EPNUM_AUDIO_FB   0x81
#define EPNUM_AUDIO_IN   0x82
#define EPNUM_VIDEO_IN   0x83

enum {
    STRID_LANGID = 0,
    STRID_MANUFACTURER,
    STRID_PRODUCT,
    STRID_SERIAL,
    STRID_AUDIO,       // 声音的描述符宏会接着用 +1（喇叭）、+2（麦克风）
    STRID_SPEAKER,
    STRID_MIC,
    STRID_CAMERA,
};

static const tusb_desc_device_t desc_device = {
    .bLength = sizeof(tusb_desc_device_t),
    .bDescriptorType = TUSB_DESC_DEVICE,
    .bcdUSB = 0x0200,
    .bDeviceClass = TUSB_CLASS_MISC,
    .bDeviceSubClass = MISC_SUBCLASS_COMMON,
    .bDeviceProtocol = MISC_PROTOCOL_IAD,
    .bMaxPacketSize0 = CFG_TUD_ENDPOINT0_SIZE,
    .idVendor = 0x303A,
    .idProduct = 0x81A0,
    .bcdDevice = 0x0100,
    .iManufacturer = STRID_MANUFACTURER,
    .iProduct = STRID_PRODUCT,
    .iSerialNumber = STRID_SERIAL,
    .bNumConfigurations = 1,
};

uint8_t const *tud_descriptor_device_cb(void)
{
    return (uint8_t const *)&desc_device;
}

// UVC 的时间戳时钟，规范里已经不用了，填一个常见值。
#define UVC_CLOCK_FREQUENCY  27000000
#define UVC_ENTITY_CAMERA    0x01
#define UVC_ENTITY_OUTPUT    0x02

#define VIDEO_DESC_LEN (                                     \
    TUD_VIDEO_DESC_IAD_LEN                                   \
    + TUD_VIDEO_DESC_STD_VC_LEN                              \
    + (TUD_VIDEO_DESC_CS_VC_LEN + 1)                         \
    + TUD_VIDEO_DESC_CAMERA_TERM_LEN                         \
    + TUD_VIDEO_DESC_OUTPUT_TERM_LEN                         \
    + TUD_VIDEO_DESC_STD_VS_LEN                              \
    + (TUD_VIDEO_DESC_CS_VS_IN_LEN + 1)                      \
    + TUD_VIDEO_DESC_CS_VS_FMT_MJPEG_LEN                     \
    + TUD_VIDEO_DESC_CS_VS_FRM_MJPEG_CONT_LEN                \
    + TUD_VIDEO_DESC_CS_VS_COLOR_MATCHING_LEN                \
    + 7)

#define W QATOM_FRAME_WIDTH
#define H QATOM_FRAME_HEIGHT
#define FPS QATOM_FRAME_RATE

#define CONFIG_TOTAL_LEN (TUD_CONFIG_DESC_LEN + TUD_AUDIO_DEVICE_DESC_LEN + VIDEO_DESC_LEN)

static const uint8_t desc_configuration[] = {
    TUD_CONFIG_DESCRIPTOR(1, ITF_NUM_TOTAL, 0, CONFIG_TOTAL_LEN, 0x00, 500),

    TUD_AUDIO_DESCRIPTOR(ITF_NUM_AUDIO_CONTROL, STRID_AUDIO, EPNUM_AUDIO_OUT, EPNUM_AUDIO_IN, EPNUM_AUDIO_FB),

    TUD_VIDEO_DESC_IAD(ITF_NUM_VIDEO_CONTROL, 2, STRID_CAMERA),
    TUD_VIDEO_DESC_STD_VC(ITF_NUM_VIDEO_CONTROL, 0, STRID_CAMERA),
    TUD_VIDEO_DESC_CS_VC(0x0150, TUD_VIDEO_DESC_CAMERA_TERM_LEN + TUD_VIDEO_DESC_OUTPUT_TERM_LEN,
                         UVC_CLOCK_FREQUENCY, ITF_NUM_VIDEO_STREAMING),
    TUD_VIDEO_DESC_CAMERA_TERM(UVC_ENTITY_CAMERA, 0, 0, 0, 0, 0, 0),
    TUD_VIDEO_DESC_OUTPUT_TERM(UVC_ENTITY_OUTPUT, VIDEO_TT_STREAMING, 0, UVC_ENTITY_CAMERA, 0),
    // bulk：只有 alt 0，端点就挂在它下面
    TUD_VIDEO_DESC_STD_VS(ITF_NUM_VIDEO_STREAMING, 0, 1, STRID_CAMERA),
    TUD_VIDEO_DESC_CS_VS_INPUT(1,
        TUD_VIDEO_DESC_CS_VS_FMT_MJPEG_LEN + TUD_VIDEO_DESC_CS_VS_FRM_MJPEG_CONT_LEN + TUD_VIDEO_DESC_CS_VS_COLOR_MATCHING_LEN,
        EPNUM_VIDEO_IN, 0, UVC_ENTITY_OUTPUT, 0, 0, 0, 0),
    TUD_VIDEO_DESC_CS_VS_FMT_MJPEG(1, 1, 0, 1, 0, 0, 0, 0),
    TUD_VIDEO_DESC_CS_VS_FRM_MJPEG_CONT(1, 0, W, H,
        W * H * 16, W * H * 16 * FPS, W * H * 16 / 8,
        10000000 / FPS, 10000000 / FPS, 10000000, 10000000 / FPS),
    TUD_VIDEO_DESC_CS_VS_COLOR_MATCHING(VIDEO_COLOR_PRIMARIES_BT709, VIDEO_COLOR_XFER_CH_BT709, VIDEO_COLOR_COEF_SMPTE170M),
    TUD_VIDEO_DESC_EP_BULK(EPNUM_VIDEO_IN, 64, 1),
};

uint8_t const *tud_descriptor_configuration_cb(uint8_t index)
{
    (void)index;
    return desc_configuration;
}

static const char *strings[] = {
    [STRID_MANUFACTURER] = "Qing",
    [STRID_PRODUCT] = "qatom",
    [STRID_SERIAL] = NULL,  // 用芯片的 MAC
    [STRID_AUDIO] = "qatom audio",
    [STRID_SPEAKER] = "qatom speaker",
    [STRID_MIC] = "qatom microphone",
    [STRID_CAMERA] = "qatom camera",
};

static uint16_t desc_str[32];

uint16_t const *tud_descriptor_string_cb(uint8_t index, uint16_t langid)
{
    (void)langid;
    size_t n;
    char serial[13];
    if (index == STRID_LANGID) {
        desc_str[1] = 0x0409;
        n = 1;
    } else {
        if (index >= sizeof(strings) / sizeof(strings[0])) {
            return NULL;
        }
        const char *s = strings[index];
        if (index == STRID_SERIAL) {
            uint8_t mac[6];
            esp_read_mac(mac, ESP_MAC_WIFI_STA);
            snprintf(serial, sizeof(serial), "%02X%02X%02X%02X%02X%02X",
                     mac[0], mac[1], mac[2], mac[3], mac[4], mac[5]);
            s = serial;
        }
        n = strlen(s);
        if (n > 31) {
            n = 31;
        }
        for (size_t i = 0; i < n; i++) {
            desc_str[1 + i] = s[i];
        }
    }
    desc_str[0] = (uint16_t)((TUSB_DESC_STRING << 8) | (2 * n + 2));
    return desc_str;
}
