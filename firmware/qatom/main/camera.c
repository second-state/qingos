// 摄像头：GC0308 出 YUV422，软件编成 JPEG，经 UVC（bulk）发出去。
// GC0308 自己不出 JPEG（esp32-camera 的 gc0308.c 只认 RGB565、YUV422、灰度）。
#include "freertos/FreeRTOS.h"
#include "freertos/semphr.h"
#include "freertos/task.h"
#include "driver/gpio.h"
#include "esp_camera.h"
#include "esp_heap_caps.h"
#include "esp_jpeg_enc.h"
#include "esp_log.h"
#include "esp_timer.h"
#include "tusb.h"
#include "qatom.h"

static const char *TAG = "camera";

// AtomS3R-CAM 的引脚（docs.m5stack.com/en/core/AtomS3R-CAM）
#define PIN_POWER_N  18  // 低电平给摄像头上电
#define PIN_XCLK     21
#define PIN_PCLK     40
#define PIN_VSYNC    10
#define PIN_HREF     14
#define PIN_SDA      12
#define PIN_SCL      9

// 一张 VGA 的 JPEG 一般几十 KB，留够余量。
#define JPEG_CAP  (160 * 1024)

static uint8_t *s_jpeg[2];
static SemaphoreHandle_t s_sent;  // 上一帧发完了

void tud_video_frame_xfer_complete_cb(uint_fast8_t ctl_idx, uint_fast8_t stm_idx)
{
    (void)ctl_idx;
    (void)stm_idx;
    xSemaphoreGive(s_sent);
}

int tud_video_commit_cb(uint_fast8_t ctl_idx, uint_fast8_t stm_idx, video_probe_and_commit_control_t const *parameters)
{
    (void)ctl_idx;
    (void)stm_idx;
    ESP_LOGI(TAG, "commit fmt %u frm %u interval %lu frame %lu payload %lu",
             parameters->bFormatIndex, parameters->bFrameIndex, parameters->dwFrameInterval,
             parameters->dwMaxVideoFrameSize, parameters->dwMaxPayloadTransferSize);
    return VIDEO_ERROR_NONE;
}

#ifndef QATOM_SELFTEST
static void stream_task(void *arg)
{
    jpeg_enc_handle_t enc = arg;
    int cur = 0;
    bool busy = false;
    bool streaming = false;
    uint32_t sent = 0;
    while (true) {
        if (tud_video_n_streaming(0, 0) != streaming) {
            streaming = !streaming;
            ESP_LOGI(TAG, "streaming %d, sent %lu", streaming, sent);
        }
        if (!streaming) {
            busy = false;
            xSemaphoreTake(s_sent, 0);
            vTaskDelay(pdMS_TO_TICKS(20));
            continue;
        }
        camera_fb_t *fb = esp_camera_fb_get();
        if (!fb) {
            vTaskDelay(pdMS_TO_TICKS(10));
            continue;
        }
        int size = 0;
        jpeg_error_t err = jpeg_enc_process(enc, fb->buf, fb->len, s_jpeg[cur], JPEG_CAP, &size);
        esp_camera_fb_return(fb);
        if (err != JPEG_ERR_OK) {
            ESP_LOGW(TAG, "jpeg: %d", err);
            continue;
        }
        // 这一帧编好时上一帧可能还在发，等它发完再交这一帧。
        if (busy && xSemaphoreTake(s_sent, pdMS_TO_TICKS(1000)) != pdTRUE) {
            ESP_LOGW(TAG, "frame %lu not sent in 1 s", sent);
            busy = false;
            continue;
        }
        busy = tud_video_n_frame_xfer(0, 0, s_jpeg[cur], size);
        if (!busy) {
            ESP_LOGW(TAG, "frame_xfer refused (%d bytes)", size);
        } else if (sent++ % 30 == 0) {
            ESP_LOGI(TAG, "frame %lu, %d bytes", sent, size);
        }
        cur ^= 1;
    }
}

#endif

#ifdef QATOM_SELFTEST
// 自检：不起 USB，取帧、编码，把大小和用时打到串口。
static void selftest_task(void *arg)
{
    jpeg_enc_handle_t enc = arg;
    while (true) {
        int64_t t0 = esp_timer_get_time();
        camera_fb_t *fb = esp_camera_fb_get();
        if (!fb) {
            ESP_LOGW(TAG, "no frame");
            vTaskDelay(pdMS_TO_TICKS(500));
            continue;
        }
        int64_t t1 = esp_timer_get_time();
        int size = 0;
        jpeg_error_t err = jpeg_enc_process(enc, fb->buf, fb->len, s_jpeg[0], JPEG_CAP, &size);
        int64_t t2 = esp_timer_get_time();
        ESP_LOGI(TAG, "frame %ux%u len %u fmt %d | grab %lld ms, jpeg %lld ms, err %d, %d bytes, %02x %02x %02x %02x",
                 fb->width, fb->height, fb->len, fb->format, (t1 - t0) / 1000, (t2 - t1) / 1000, err, size,
                 fb->buf[0], fb->buf[1], fb->buf[2], fb->buf[3]);
        esp_camera_fb_return(fb);
        vTaskDelay(pdMS_TO_TICKS(1000));
    }
}
#endif

esp_err_t camera_start(void)
{
    gpio_config_t power = {
        .pin_bit_mask = 1ULL << PIN_POWER_N,
        .mode = GPIO_MODE_OUTPUT,
        .pull_down_en = GPIO_PULLDOWN_ENABLE,
    };
    gpio_config(&power);
    gpio_set_level(PIN_POWER_N, 0);
    vTaskDelay(pdMS_TO_TICKS(500));

    camera_config_t cfg = {
        .pin_pwdn = -1,
        .pin_reset = -1,
        .pin_xclk = PIN_XCLK,
        .pin_sccb_sda = PIN_SDA,
        .pin_sccb_scl = PIN_SCL,
        .pin_d7 = 13,
        .pin_d6 = 11,
        .pin_d5 = 17,
        .pin_d4 = 4,
        .pin_d3 = 48,
        .pin_d2 = 46,
        .pin_d1 = 42,
        .pin_d0 = 3,
        .pin_vsync = PIN_VSYNC,
        .pin_href = PIN_HREF,
        .pin_pclk = PIN_PCLK,
        .xclk_freq_hz = 20000000,
        .ledc_timer = LEDC_TIMER_0,
        .ledc_channel = LEDC_CHANNEL_0,
        .pixel_format = PIXFORMAT_YUV422,
        .frame_size = FRAMESIZE_VGA,
        .fb_count = 2,
        .fb_location = CAMERA_FB_IN_PSRAM,
        .grab_mode = CAMERA_GRAB_LATEST,
        .sccb_i2c_port = 1,
    };
    esp_err_t err = esp_camera_init(&cfg);
    if (err != ESP_OK) {
        ESP_LOGE(TAG, "init: %s", esp_err_to_name(err));
        return err;
    }

    jpeg_enc_config_t jcfg = DEFAULT_JPEG_ENC_CONFIG();
    jcfg.width = QATOM_FRAME_WIDTH;
    jcfg.height = QATOM_FRAME_HEIGHT;
    jcfg.quality = 60;
    jpeg_enc_handle_t enc;
    if (jpeg_enc_open(&jcfg, &enc) != JPEG_ERR_OK) {
        return ESP_FAIL;
    }
    for (int i = 0; i < 2; i++) {
        s_jpeg[i] = heap_caps_malloc(JPEG_CAP, MALLOC_CAP_SPIRAM);
        if (!s_jpeg[i]) {
            return ESP_ERR_NO_MEM;
        }
    }
    s_sent = xSemaphoreCreateBinary();
#ifdef QATOM_SELFTEST
    xTaskCreatePinnedToCore(selftest_task, "selftest", 6144, enc, 4, NULL, 1);
#else
    xTaskCreatePinnedToCore(stream_task, "uvc", 6144, enc, 4, NULL, 1);
#endif
    ESP_LOGI(TAG, "GC0308 %dx%d", QATOM_FRAME_WIDTH, QATOM_FRAME_HEIGHT);
    return ESP_OK;
}
