// 擎 · 门口的眼睛：ESP32-CAM（AI-Thinker 板）
//
// 它不传画面，只报一件事：“门口有人”。端侧比对前后两帧，动得够多就通过局域网告诉擎
// （POST /api/event，带控制台口令），擎念出来。画面不出门，不上云——这是方案里 12:00 那个场景。
//
// 烧录：Arduino IDE 选 AI Thinker ESP32-CAM，填下面四个常量。
// 协议就是控制台的接口，任何能发 HTTP 的小设备都能照着报事：
//   POST http://<擎的地址>/api/event
//   X-Qing-Code: <口令>
//   {"source":"门口摄像头","text":"门口有人"}

#include <WiFi.h>
#include <HTTPClient.h>
#include "esp_camera.h"

const char* WIFI_SSID = "你的WiFi";
const char* WIFI_PASS = "你的密码";
const char* QING_URL  = "http://192.168.1.50/api/event";   // 擎的地址（串口或屏上有）
const char* QING_CODE = "1234";                            // 控制台口令

const int   MOTION_PERCENT = 6;      // 多少比例的像素变了算“有动静”
const int   PIXEL_DELTA    = 40;     // 一个像素变多少算变了
const unsigned long COOLDOWN_MS = 60 * 1000;   // 报过一次，一分钟内不再报

// AI-Thinker ESP32-CAM 的引脚
#define PWDN_GPIO_NUM     32
#define RESET_GPIO_NUM    -1
#define XCLK_GPIO_NUM      0
#define SIOD_GPIO_NUM     26
#define SIOC_GPIO_NUM     27
#define Y9_GPIO_NUM       35
#define Y8_GPIO_NUM       34
#define Y7_GPIO_NUM       39
#define Y6_GPIO_NUM       36
#define Y5_GPIO_NUM       21
#define Y4_GPIO_NUM       19
#define Y3_GPIO_NUM       18
#define Y2_GPIO_NUM        5
#define VSYNC_GPIO_NUM    25
#define HREF_GPIO_NUM     23
#define PCLK_GPIO_NUM     22

static uint8_t* last = nullptr;
static size_t lastLen = 0;
static unsigned long lastReport = 0;

void setupCamera() {
  camera_config_t c = {};
  c.ledc_channel = LEDC_CHANNEL_0; c.ledc_timer = LEDC_TIMER_0;
  c.pin_d0 = Y2_GPIO_NUM; c.pin_d1 = Y3_GPIO_NUM; c.pin_d2 = Y4_GPIO_NUM; c.pin_d3 = Y5_GPIO_NUM;
  c.pin_d4 = Y6_GPIO_NUM; c.pin_d5 = Y7_GPIO_NUM; c.pin_d6 = Y8_GPIO_NUM; c.pin_d7 = Y9_GPIO_NUM;
  c.pin_xclk = XCLK_GPIO_NUM; c.pin_pclk = PCLK_GPIO_NUM; c.pin_vsync = VSYNC_GPIO_NUM; c.pin_href = HREF_GPIO_NUM;
  c.pin_sccb_sda = SIOD_GPIO_NUM; c.pin_sccb_scl = SIOC_GPIO_NUM;
  c.pin_pwdn = PWDN_GPIO_NUM; c.pin_reset = RESET_GPIO_NUM;
  c.xclk_freq_hz = 20000000;
  c.pixel_format = PIXFORMAT_GRAYSCALE;   // 灰度，比对方便，也不需要 PSRAM
  c.frame_size = FRAMESIZE_QQVGA;         // 160×120 够看“有没有人”
  c.fb_count = 1;
  if (esp_camera_init(&c) != ESP_OK) {
    Serial.println("摄像头起不来");
    while (true) delay(1000);
  }
}

void report() {
  if (WiFi.status() != WL_CONNECTED) return;
  HTTPClient http;
  http.begin(QING_URL);
  http.addHeader("Content-Type", "application/json");
  http.addHeader("X-Qing-Code", QING_CODE);
  int code = http.POST("{\"source\":\"门口摄像头\",\"text\":\"门口有人\"}");
  Serial.printf("报了：%d\n", code);
  http.end();
}

void setup() {
  Serial.begin(115200);
  setupCamera();
  WiFi.begin(WIFI_SSID, WIFI_PASS);
  while (WiFi.status() != WL_CONNECTED) { delay(500); Serial.print("."); }
  Serial.printf("\n连上了 %s\n", WiFi.localIP().toString().c_str());
}

void loop() {
  camera_fb_t* fb = esp_camera_fb_get();
  if (!fb) { delay(200); return; }
  if (last && lastLen == fb->len) {
    size_t changed = 0;
    for (size_t i = 0; i < fb->len; i += 2) {        // 隔一个像素看一个，省点力气
      int d = (int)fb->buf[i] - (int)last[i];
      if (d > PIXEL_DELTA || d < -PIXEL_DELTA) changed++;
    }
    int percent = (int)(changed * 200 / fb->len);
    if (percent >= MOTION_PERCENT && millis() - lastReport > COOLDOWN_MS) {
      lastReport = millis();
      Serial.printf("有动静：%d%%\n", percent);
      report();
    }
  } else {
    free(last);
    last = (uint8_t*)malloc(fb->len);
    lastLen = fb->len;
  }
  if (last) memcpy(last, fb->buf, fb->len);
  esp_camera_fb_return(fb);
  delay(250);
}
