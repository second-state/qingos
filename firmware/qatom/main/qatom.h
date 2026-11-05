#pragma once

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include "esp_err.h"

// GC0308 最大 VGA。帧率是描述符里报的上限，实际看 JPEG 编码多快。
#define QATOM_FRAME_WIDTH   640
#define QATOM_FRAME_HEIGHT  480
#define QATOM_FRAME_RATE    15

// 运行记录：ESP_LOG 另存一份，写进 diag 分区。
void diag_start(void);

// 摄像头：上电、初始化，起一个任务把画面编成 JPEG 交给 USB。
esp_err_t camera_start(void);

// 语音底座（Atomic Voice Base）：I2C、I/O 扩展芯片、I2S、ES8311。
esp_err_t voice_init(void);
esp_err_t voice_play(uint8_t *buf, size_t len, void *ctx);
esp_err_t voice_record(uint8_t *buf, size_t len, size_t *read, void *ctx);
void voice_mute(uint32_t mute, void *ctx);
void voice_volume(uint32_t volume, void *ctx);
esp_err_t voice_read_stereo(int16_t *buf, size_t frames);  // 双声道原样：左麦克风，右放音回送
void voice_set_gain(float db);
