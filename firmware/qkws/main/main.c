// 命令词试验（ADR 0024）：AtomS3R + Atomic Voice Base 上跑 ESP-SR，不起 USB 声卡，日志走 USB 串口。
// 命令词一直听（MultiNet7 中文）。WakeNet9「小鸭小鸭」也开着，只为比一比，设计里没有它。
// 声卡 48 kHz 双声道（左麦克风、右放音回送），降到 16 kHz 按 "MR" 喂 AFE（带回声消除）。
// 结果见 README.md。
#include <math.h>
#include <stdlib.h>
#include <string.h>
#include "freertos/FreeRTOS.h"
#include "freertos/task.h"
#include "esp_log.h"
#include "esp_timer.h"
#include "esp_heap_caps.h"
#include "esp_afe_sr_models.h"
#include "esp_mn_models.h"
#include "esp_mn_speech_commands.h"
#include "model_path.h"
#include "driver/usb_serial_jtag.h"
#include "qatom.h"

static const char *TAG = "kws";

static const struct { int id; const char *pinyin; const char *zh; } CMDS[] = {
    {1, "zuo xia", "坐下"},
    {2, "zhan qi lai", "站起来"},
    {3, "guo lai", "过来"},
    {4, "bie dong", "别动"},
    {5, "an jing", "安静"},
    {6, "xiao ya zuo xia", "小鸭坐下"},
    {7, "xiao ya guo lai", "小鸭过来"},
    {8, "wang qian zou", "往前走"},
    {9, "zhuan ge quan", "转个圈"},
    {10, "ting", "停"},
};

#define TAPS 31
static float s_fir[TAPS];

static const esp_afe_sr_iface_t *s_afe;
static esp_afe_sr_data_t *s_afe_data;
static volatile int64_t s_feed_us, s_detect_us;
static volatile int s_peak;
static volatile int s_clips;  // 10 秒里削顶的样点数（48 kHz 麦克风声道）
static volatile float s_gain = 30.0f;

static void fir_init(void)
{
    // 低通 7 kHz（48 kHz 下），Hamming 窗
    const float fc = 7000.0f / 48000.0f;
    float sum = 0;
    for (int i = 0; i < TAPS; i++) {
        int m = i - TAPS / 2;
        float h = m == 0 ? 2 * fc : sinf(2 * (float)M_PI * fc * m) / ((float)M_PI * m);
        h *= 0.54f - 0.46f * cosf(2 * (float)M_PI * i / (TAPS - 1));
        s_fir[i] = h;
        sum += h;
    }
    for (int i = 0; i < TAPS; i++) {
        s_fir[i] /= sum;
    }
}

// 提示音：n 声 1 kHz，每声 120 ms，中间隔 80 ms。
static void beep(int n)
{
    static int16_t buf[48000 / 100];  // 10 ms
    for (int b = 0; b < n; b++) {
        for (int k = 0; k < 12; k++) {
            for (int i = 0; i < 480; i++) {
                buf[i] = (int16_t)(6000 * sinf(2 * (float)M_PI * 1000 * (k * 480 + i) / 48000));
            }
            voice_play((uint8_t *)buf, sizeof(buf), NULL);
        }
        memset(buf, 0, sizeof(buf));
        for (int k = 0; k < 8; k++) {
            voice_play((uint8_t *)buf, sizeof(buf), NULL);
        }
    }
}

static void feed_task(void *arg)
{
    int chunk = s_afe->get_feed_chunksize(s_afe_data);
    int nch = s_afe->get_feed_channel_num(s_afe_data);
    ESP_LOGI(TAG, "feed chunk %d, channels %d", chunk, nch);
    int in_frames = chunk * 3;
    // 前面留 TAPS 帧历史
    int16_t *in = heap_caps_malloc((in_frames + TAPS) * 2 * sizeof(int16_t), MALLOC_CAP_SPIRAM);
    int16_t *out = heap_caps_malloc(chunk * nch * sizeof(int16_t), MALLOC_CAP_SPIRAM);
    memset(in, 0, (in_frames + TAPS) * 2 * sizeof(int16_t));
    while (true) {
        memmove(in, in + in_frames * 2, TAPS * 2 * sizeof(int16_t));
        if (voice_read_stereo(in + TAPS * 2, in_frames) != ESP_OK) {
            vTaskDelay(pdMS_TO_TICKS(10));
            continue;
        }
        int64_t t0 = esp_timer_get_time();
        int clips = 0;
        for (int i = TAPS; i < TAPS + in_frames; i++) {
            int v = in[i * 2];
            clips += (v >= 32767 || v <= -32768);
        }
        s_clips += clips;
        int peak = s_peak;
        for (int o = 0; o < chunk; o++) {
            int base = o * 3 + 1;  // 输出样点对着 in[TAPS + o*3]，窗口是它前面的 TAPS 帧
            float l = 0, r = 0;
            for (int k = 0; k < TAPS; k++) {
                l += s_fir[k] * in[(base + k) * 2];
                r += s_fir[k] * in[(base + k) * 2 + 1];
            }
            int li = (int)lrintf(l), ri = (int)lrintf(r);
            li = li > 32767 ? 32767 : (li < -32768 ? -32768 : li);
            ri = ri > 32767 ? 32767 : (ri < -32768 ? -32768 : ri);
            out[o * nch] = li;
            if (nch > 1) {
                out[o * nch + 1] = ri;
            }
            peak = abs(li) > peak ? abs(li) : peak;
        }
        s_peak = peak;
        s_afe->feed(s_afe_data, out);
        s_feed_us += esp_timer_get_time() - t0;
    }
}

static void detect_task(void *arg)
{
    srmodel_list_t *models = arg;
    char *mn_name = esp_srmodel_filter(models, ESP_MN_PREFIX, ESP_MN_CHINESE);
    esp_mn_iface_t *mn = esp_mn_handle_from_name(mn_name);
    model_iface_data_t *mn_data = mn->create(mn_name, 6000);
    esp_mn_commands_clear();
    for (size_t i = 0; i < sizeof(CMDS) / sizeof(CMDS[0]); i++) {
        if (esp_mn_commands_add(CMDS[i].id, CMDS[i].pinyin) != ESP_OK) {
            ESP_LOGW(TAG, "命令加不进去：%s", CMDS[i].zh);
        }
    }
    esp_mn_error_t *err = esp_mn_commands_update();
    if (err) {
        for (int i = 0; i < err->num; i++) {
            ESP_LOGW(TAG, "命令不认：%s", err->phrases[i]->string);
        }
    }
    mn->print_active_speech_commands(mn_data);
    ESP_LOGI(TAG, "multinet %s, chunk %d; afe fetch chunk %d", mn_name,
             mn->get_samp_chunksize(mn_data), s_afe->get_fetch_chunksize(s_afe_data));

    int64_t awake_until = 0, last_report = esp_timer_get_time();
    while (true) {
        afe_fetch_result_t *res = s_afe->fetch(s_afe_data);
        if (!res || res->ret_value == ESP_FAIL) {
            continue;
        }
        int64_t t0 = esp_timer_get_time();
        if (res->wakeup_state == WAKENET_DETECTED) {
            ESP_LOGI(TAG, ">>> 唤醒：小鸭小鸭");
            awake_until = t0 + 6000000;
            beep(1);  // 不清命令词：「小鸭坐下」开头的「小鸭」会先触发唤醒
        }
        esp_mn_state_t st = mn->detect(mn_data, res->data);
        if (st == ESP_MN_STATE_DETECTED) {
            esp_mn_results_t *r = mn->get_results(mn_data);
            const char *zh = "?";
            for (size_t i = 0; i < sizeof(CMDS) / sizeof(CMDS[0]); i++) {
                if (CMDS[i].id == r->command_id[0]) {
                    zh = CMDS[i].zh;
                }
            }
            ESP_LOGI(TAG, ">>> 命令：%s（%s，概率 %.2f，%s）", zh, r->string, r->prob[0],
                     t0 < awake_until ? "唤醒窗口里" : "没唤醒");
            mn->clean(mn_data);
            beep(2);
        } else if (st == ESP_MN_STATE_TIMEOUT) {
            mn->clean(mn_data);
        }
        int64_t now = esp_timer_get_time();
        s_detect_us += now - t0;
        if (now - last_report > 10000000) {
            float span = (float)(now - last_report);
            ESP_LOGI(TAG, "10 秒：喂数据 %.0f%%，命令词 %.0f%%（各占一个核的比例），麦克风峰值 %d，削顶 %d 点，增益 %.0f dB，"
                     "PSRAM 剩 %u KB，内部 RAM 剩 %u KB",
                     100 * s_feed_us / span, 100 * s_detect_us / span, s_peak, s_clips, s_gain,
                     (unsigned)(heap_caps_get_free_size(MALLOC_CAP_SPIRAM) / 1024),
                     (unsigned)(heap_caps_get_free_size(MALLOC_CAP_INTERNAL) / 1024));
            s_feed_us = s_detect_us = 0;
            s_peak = 0;
            s_clips = 0;
            last_report = now;
        }
    }
}

// 串口里打「g30」回车：把麦克风增益改成 30 dB。
static void console_task(void *arg)
{
    usb_serial_jtag_driver_config_t cfg = USB_SERIAL_JTAG_DRIVER_CONFIG_DEFAULT();
    usb_serial_jtag_driver_install(&cfg);
    char line[16];
    int n = 0;
    while (true) {
        uint8_t c;
        if (usb_serial_jtag_read_bytes(&c, 1, portMAX_DELAY) != 1) {
            continue;
        }
        if (c == '\r' || c == '\n') {
            line[n] = 0;
            if (n > 1 && line[0] == 'g') {
                float db = strtof(line + 1, NULL);
                if (db >= 0 && db <= 42) {
                    voice_set_gain(db);
                    s_gain = db;
                    ESP_LOGI(TAG, ">>> 增益改成 %.0f dB", db);
                }
            }
            n = 0;
        } else if (n < (int)sizeof(line) - 1) {
            line[n++] = c;
        }
    }
}

void app_main(void)
{
    ESP_LOGI(TAG, "开机 PSRAM 剩 %u KB", (unsigned)(heap_caps_get_free_size(MALLOC_CAP_SPIRAM) / 1024));
    if (voice_init() != ESP_OK) {
        ESP_LOGE(TAG, "语音底座起不来");
        return;
    }
    voice_set_gain(s_gain);  // qatom 默认 42 dB，这里会削顶
    fir_init();
    beep(3);  // 开机响三声
    srmodel_list_t *models = esp_srmodel_init("model");
    if (!models) {
        ESP_LOGE(TAG, "model 分区里没有模型");
        return;
    }
    for (int i = 0; i < models->num; i++) {
        ESP_LOGI(TAG, "模型 %s", models->model_name[i]);
    }
    afe_config_t *cfg = afe_config_init("MR", models, AFE_TYPE_SR, AFE_MODE_LOW_COST);
    cfg->wakenet_model_name = esp_srmodel_filter(models, ESP_WN_PREFIX, NULL);
    afe_config_print(cfg);
    s_afe = esp_afe_handle_from_config(cfg);
    s_afe_data = s_afe->create_from_config(cfg);
    afe_config_free(cfg);
    ESP_LOGI(TAG, "AFE 起来后 PSRAM 剩 %u KB", (unsigned)(heap_caps_get_free_size(MALLOC_CAP_SPIRAM) / 1024));

    xTaskCreatePinnedToCore(feed_task, "feed", 8 * 1024, NULL, 5, NULL, 0);
    xTaskCreate(console_task, "console", 3 * 1024, NULL, 3, NULL);
    xTaskCreatePinnedToCore(detect_task, "detect", 8 * 1024, models, 5, NULL, 1);
}
