// qatom：AtomS3R-CAM + Atomic Voice Base 当一个 USB 复合设备。
// 主机那头看到一个标准摄像头（UVC，MJPEG）和一块标准声卡（UAC2，麦克风 + 喇叭），不用装驱动。
#include <math.h>
#include <stdlib.h>
#include "freertos/FreeRTOS.h"
#include "freertos/task.h"
#include "esp_log.h"
#include "usb_device_uac.h"
#include "tusb.h"
#include "uac_config.h"
#include "qatom.h"

static const char *TAG = "qatom";

#ifdef QATOM_SELFTEST
// 自检：喇叭响一秒 1 kHz，然后每秒报一次麦克风的峰值。USB 不起，串口留给日志。
static void voice_selftest(void)
{
    static int16_t buf[DEFAULT_SAMPLE_RATE / 100];  // 10 ms
    size_t n = sizeof(buf) / sizeof(buf[0]);
    for (int k = 0; k < 100; k++) {
        for (size_t i = 0; i < n; i++) {
            buf[i] = (int16_t)(8000 * sinf(2 * (float)M_PI * 1000 * (k * n + i) / DEFAULT_SAMPLE_RATE));
        }
        voice_play((uint8_t *)buf, sizeof(buf), NULL);
    }
    while (true) {
        int peak = 0;
        for (int k = 0; k < 100; k++) {
            size_t got;
            voice_record((uint8_t *)buf, sizeof(buf), &got, NULL);
            for (size_t i = 0; i < n; i++) {
                peak = abs(buf[i]) > peak ? abs(buf[i]) : peak;
            }
        }
        ESP_LOGI(TAG, "mic peak %d", peak);
    }
}
#endif

void tud_mount_cb(void)
{
    ESP_LOGI(TAG, "usb mounted");
}

void tud_umount_cb(void)
{
    ESP_LOGI(TAG, "usb unmounted");
}

void app_main(void)
{
    diag_start();
    // 底座没插也照样起：声卡还在，录到的是静音。
    if (voice_init() != ESP_OK) {
        ESP_LOGW(TAG, "no voice");
    }
    if (camera_start() != ESP_OK) {
        ESP_LOGW(TAG, "no camera");
    }

#ifdef QATOM_SELFTEST
    voice_selftest();
#else
    // 声音组件负责起 USB（PHY、TinyUSB、任务）；描述符和摄像头是这边的。
    uac_device_config_t uac = {
        .output_cb = voice_play,
        .input_cb = voice_record,
        .set_mute_cb = voice_mute,
        .set_volume_cb = voice_volume,
        .spk_itf_num = ITF_NUM_AUDIO_STREAMING_SPK,
        .mic_itf_num = ITF_NUM_AUDIO_STREAMING_MIC,
    };
    ESP_ERROR_CHECK(uac_device_init(&uac));
#endif
}
