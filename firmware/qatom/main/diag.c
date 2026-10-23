// 运行记录：USB 口当摄像头和声卡时串口没了。ESP_LOG 的输出另存一份在内存里，
// 开机后第 10、20、40 秒写进 diag 分区。进下载模式后 `esptool read-flash 0x110000 0x4000` 读出来。
#include <stdarg.h>
#include <stdio.h>
#include <string.h>
#include "freertos/FreeRTOS.h"
#include "freertos/task.h"
#include "esp_log.h"
#include "esp_partition.h"
#include "qatom.h"

#define DIAG_SIZE 0x4000

static char s_buf[DIAG_SIZE];
static size_t s_len;
static portMUX_TYPE s_lock = portMUX_INITIALIZER_UNLOCKED;
static vprintf_like_t s_next;

static int diag_vprintf(const char *fmt, va_list args)
{
    char line[160];
    va_list copy;
    va_copy(copy, args);
    int n = vsnprintf(line, sizeof(line), fmt, copy);
    va_end(copy);
    if (n > 0) {
        n = n < (int)sizeof(line) ? n : (int)sizeof(line) - 1;
        portENTER_CRITICAL(&s_lock);
        if (s_len + n < DIAG_SIZE) {
            memcpy(s_buf + s_len, line, n);
            s_len += n;
        }
        portEXIT_CRITICAL(&s_lock);
    }
    return s_next(fmt, args);
}

static void diag_task(void *arg)
{
    const esp_partition_t *part = arg;
    const int at[] = {10, 20, 40};
    TickType_t start = xTaskGetTickCount();
    for (size_t i = 0; i < sizeof(at) / sizeof(at[0]); i++) {
        TickType_t target = start + pdMS_TO_TICKS(at[i] * 1000);
        TickType_t now = xTaskGetTickCount();
        if (target > now) {
            vTaskDelay(target - now);
        }
        esp_partition_erase_range(part, 0, DIAG_SIZE);
        esp_partition_write(part, 0, s_buf, s_len < DIAG_SIZE ? s_len + 1 : DIAG_SIZE);
    }
    vTaskDelete(NULL);
}

void diag_start(void)
{
    const esp_partition_t *part = esp_partition_find_first(ESP_PARTITION_TYPE_DATA, 0x40, "diag");
    if (!part) {
        return;
    }
    s_next = esp_log_set_vprintf(diag_vprintf);
    xTaskCreate(diag_task, "diag", 3072, (void *)part, 1, NULL);
}
