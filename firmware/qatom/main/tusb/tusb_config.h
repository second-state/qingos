// TinyUSB 配置：一个设备上两个功能，声音（UAC2）和摄像头（UVC）。
// 声音的配置来自 usb_device_uac 组件（AS_PART 模式），这里只加摄像头。
#pragma once

#include "sdkconfig.h"

// 接口号：声音在前（usb_device_uac 的描述符宏从 0 开始排），摄像头在后。
enum {
    ITF_NUM_AUDIO_CONTROL = 0,
    ITF_NUM_AUDIO_STREAMING_SPK,
    ITF_NUM_AUDIO_STREAMING_MIC,
    ITF_NUM_VIDEO_CONTROL,
    ITF_NUM_VIDEO_STREAMING,
    ITF_NUM_TOTAL
};

#include "uac_config.h"
#include "uac_descriptors.h"
#include "tusb_config_uac.h"

#define CFG_TUSB_RHPORT0_MODE    (OPT_MODE_DEVICE | OPT_MODE_FULL_SPEED)
#define CFG_TUSB_OS              OPT_OS_FREERTOS
#define CFG_TUSB_OS_INC_PATH     freertos/
#define CFG_TUSB_DEBUG           0
#define CFG_TUD_ENABLED          1
#define CFG_TUSB_MEM_SECTION
#define CFG_TUSB_MEM_ALIGN       __attribute__((aligned(4)))
#define CFG_TUD_ENDPOINT0_SIZE   64

// 摄像头：一路 MJPEG，走 bulk。全速 USB 的同步带宽留给声音。
#define CFG_TUD_VIDEO                       1
#define CFG_TUD_VIDEO_STREAMING             1
#define CFG_TUD_VIDEO_STREAMING_BULK        1
#define CFG_TUD_VIDEO_STREAMING_EP_BUFSIZE  512
