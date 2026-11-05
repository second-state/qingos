// 语音底座（Atomic Voice Base，SKU A149）：ES8311 编解码 + NS4150B 功放 + 模拟麦克风。
// USB 那头是单声道 16 位；I2S 这头是双声道 16 位（BCLK = 32 × 采样率，ES8311 拿 BCLK 当 MCLK）。
#include <stdlib.h>
#include <string.h>
#include "driver/i2c_master.h"
#include "esp_check.h"
#include "driver/i2s_std.h"
#include "esp_codec_dev.h"
#include "esp_codec_dev_defaults.h"
#include "esp_log.h"
#include "uac_config.h"
#include "qatom.h"

static const char *TAG = "voice";

// 底座插在 AtomS3R 上时的引脚（m5stack/M5Atomic-EchoBase、xiaozhi-esp32 的板级配置）
#define PIN_I2C_SDA  38
#define PIN_I2C_SCL  39
#define PIN_BCLK     8
#define PIN_WS       6
#define PIN_DOUT     5  // ESP → ES8311，放音
#define PIN_DIN      7  // ES8311 → ESP，录音

// I/O 扩展芯片 PI4IOE5V6408，P0 开功放。寄存器写法照 M5 的库。
#define PI4IOE_ADDR     0x43
#define PI4IOE_IO_DIR   0x03
#define PI4IOE_IO_OUT   0x05
#define PI4IOE_IO_PP    0x07
#define PI4IOE_PULLUP   0x0D

#define FRAME_MAX  (DEFAULT_SAMPLE_RATE / 1000 * 20)  // 一次最多 20 ms

static esp_codec_dev_handle_t s_codec;
static int16_t s_stereo[FRAME_MAX * 2];

static esp_err_t expander_init(i2c_master_bus_handle_t bus)
{
    i2c_master_dev_handle_t dev;
    i2c_device_config_t cfg = {
        .dev_addr_length = I2C_ADDR_BIT_LEN_7,
        .device_address = PI4IOE_ADDR,
        .scl_speed_hz = 100000,
    };
    ESP_RETURN_ON_ERROR(i2c_master_bus_add_device(bus, &cfg, &dev), TAG, "expander");
    const uint8_t writes[][2] = {
        {PI4IOE_IO_PP, 0x00},
        {PI4IOE_PULLUP, 0xFF},
        {PI4IOE_IO_DIR, 0x6F},
        {PI4IOE_IO_OUT, 0xFF},
    };
    for (size_t i = 0; i < sizeof(writes) / sizeof(writes[0]); i++) {
        ESP_RETURN_ON_ERROR(i2c_master_transmit(dev, writes[i], 2, 100), TAG, "expander write");
    }
    return ESP_OK;
}

esp_err_t voice_init(void)
{
    i2c_master_bus_handle_t bus;
    i2c_master_bus_config_t bus_cfg = {
        .i2c_port = I2C_NUM_0,
        .sda_io_num = PIN_I2C_SDA,
        .scl_io_num = PIN_I2C_SCL,
        .clk_source = I2C_CLK_SRC_DEFAULT,
        .glitch_ignore_cnt = 7,
        .flags.enable_internal_pullup = true,
    };
    ESP_RETURN_ON_ERROR(i2c_new_master_bus(&bus_cfg, &bus), TAG, "i2c");
    if (i2c_master_probe(bus, ES8311_CODEC_DEFAULT_ADDR >> 1, 100) != ESP_OK
            || i2c_master_probe(bus, PI4IOE_ADDR, 100) != ESP_OK) {
        ESP_LOGW(TAG, "voice base not found");
        return ESP_ERR_NOT_FOUND;
    }
    ESP_RETURN_ON_ERROR(expander_init(bus), TAG, "expander");

    i2s_chan_handle_t tx, rx;
    i2s_chan_config_t chan = I2S_CHANNEL_DEFAULT_CONFIG(I2S_NUM_0, I2S_ROLE_MASTER);
    chan.auto_clear = true;
    ESP_RETURN_ON_ERROR(i2s_new_channel(&chan, &tx, &rx), TAG, "i2s channel");
    i2s_std_config_t std = {
        .clk_cfg = I2S_STD_CLK_DEFAULT_CONFIG(DEFAULT_SAMPLE_RATE),
        .slot_cfg = I2S_STD_PHILIPS_SLOT_DEFAULT_CONFIG(I2S_DATA_BIT_WIDTH_16BIT, I2S_SLOT_MODE_STEREO),
        .gpio_cfg = {
            .mclk = I2S_GPIO_UNUSED,
            .bclk = PIN_BCLK,
            .ws = PIN_WS,
            .dout = PIN_DOUT,
            .din = PIN_DIN,
        },
    };
    ESP_RETURN_ON_ERROR(i2s_channel_init_std_mode(tx, &std), TAG, "i2s tx");
    ESP_RETURN_ON_ERROR(i2s_channel_init_std_mode(rx, &std), TAG, "i2s rx");
    i2s_channel_enable(tx);
    i2s_channel_enable(rx);

    audio_codec_i2c_cfg_t i2c_cfg = {
        .port = I2C_NUM_0,
        .addr = ES8311_CODEC_DEFAULT_ADDR,
        .bus_handle = bus,
    };
    audio_codec_i2s_cfg_t i2s_cfg = {
        .port = I2S_NUM_0,
        .rx_handle = rx,
        .tx_handle = tx,
    };
    es8311_codec_cfg_t es_cfg = {
        .ctrl_if = audio_codec_new_i2c_ctrl(&i2c_cfg),
        .gpio_if = audio_codec_new_gpio(),
        .codec_mode = ESP_CODEC_DEV_WORK_MODE_BOTH,
        .pa_pin = -1,
        .use_mclk = false,
    };
    esp_codec_dev_cfg_t dev_cfg = {
        .dev_type = ESP_CODEC_DEV_TYPE_IN_OUT,
        .codec_if = es8311_codec_new(&es_cfg),
        .data_if = audio_codec_new_i2s_data(&i2s_cfg),
    };
    s_codec = esp_codec_dev_new(&dev_cfg);
    if (!s_codec) {
        return ESP_FAIL;
    }
    esp_codec_dev_sample_info_t fs = {
        .bits_per_sample = 16,
        .channel = 2,
        .sample_rate = DEFAULT_SAMPLE_RATE,
    };
    if (esp_codec_dev_open(s_codec, &fs) != ESP_CODEC_DEV_OK) {
        s_codec = NULL;
        return ESP_FAIL;
    }
    esp_codec_dev_set_out_vol(s_codec, 70);
    // 麦克风增益开到 ES8311 的最大 42 dB。30 dB 时在板子上离 Atom 一臂说话，最响的一帧只有满刻度的 0.02 到 0.03，
    // 刚碰到断句的门限（2026-10-26 量的）。36 dB 时近处说话也过不了门限（2026-10-29）。
    // 10-28 量到的「削顶」是开始听时的提示音从喇叭灌进麦克风，不是人声。在模拟这一段放大，比主机那头用软件放大少带底噪。
    esp_codec_dev_set_in_gain(s_codec, 42.0);
    ESP_LOGI(TAG, "ES8311 %d Hz", DEFAULT_SAMPLE_RATE);
    return ESP_OK;
}

esp_err_t voice_play(uint8_t *buf, size_t len, void *ctx)
{
    (void)ctx;
    if (!s_codec) {
        return ESP_OK;
    }
    const int16_t *mono = (const int16_t *)buf;
    size_t n = len / 2;
    while (n > 0) {
        size_t k = n < FRAME_MAX ? n : FRAME_MAX;
        for (size_t i = 0; i < k; i++) {
            s_stereo[2 * i] = mono[i];
            s_stereo[2 * i + 1] = mono[i];
        }
        esp_codec_dev_write(s_codec, s_stereo, k * 4);
        mono += k;
        n -= k;
    }
    return ESP_OK;
}

// 左声道是麦克风；右声道是 ES8311 回送的放音（给回声消除用），不要。
esp_err_t voice_record(uint8_t *buf, size_t len, size_t *read, void *ctx)
{
    (void)ctx;
    int16_t *mono = (int16_t *)buf;
    size_t n = len / 2;
    if (!s_codec) {
        memset(buf, 0, len);
        *read = len;
        return ESP_OK;
    }
    static int16_t in[FRAME_MAX * 2];
    size_t done = 0;
    while (done < n) {
        size_t k = (n - done) < FRAME_MAX ? (n - done) : FRAME_MAX;
        if (esp_codec_dev_read(s_codec, in, k * 4) != ESP_CODEC_DEV_OK) {
            return ESP_FAIL;
        }
        for (size_t i = 0; i < k; i++) {
            mono[done + i] = in[2 * i];
        }
        done += k;
    }
    *read = len;
    return ESP_OK;
}

void voice_mute(uint32_t mute, void *ctx)
{
    (void)ctx;
    if (s_codec) {
        esp_codec_dev_set_out_mute(s_codec, mute != 0);
    }
}

void voice_volume(uint32_t volume, void *ctx)
{
    (void)ctx;
    if (s_codec) {
        esp_codec_dev_set_out_vol(s_codec, (int)volume);
    }
}

// 下面两个给 firmware/qkws（命令词试验）用：它要双声道原样（右声道给回声消除），还要改增益。
esp_err_t voice_read_stereo(int16_t *buf, size_t frames)
{
    if (!s_codec) {
        return ESP_FAIL;
    }
    return esp_codec_dev_read(s_codec, buf, frames * 4) == ESP_CODEC_DEV_OK ? ESP_OK : ESP_FAIL;
}

void voice_set_gain(float db)
{
    if (s_codec) {
        esp_codec_dev_set_in_gain(s_codec, db);
    }
}
