// 擎 · MCU 端固件（Arduino UNO Q 上的 STM32U585）
//
// 它管实时的东西：灯环动画、按键去抖、静音开关、距离传感器。核心（Linux 那边的 qing）
// 只告诉它“现在是什么状态”，灯怎么画它自己定，核心忙着的时候灯也不卡。
//
// 线：UNO Q 的 MPU（Linux）和 MCU 之间有一条专用串口——Linux 侧 /dev/ttyHS1，MCU 侧 Serial2
// （LPUART1）。Arduino 官方 Linux 上这条线被 Router Bridge 占着；我们自己的 Linux 没有那个东西，
// 这条线就是桥。波特率 115200，一行一条 ASCII，`\n` 结尾（协议见 crates/qing-bridge/src/lib.rs）。
//
// 硬件：Qwiic 口接 Modulino Pixels（8 颗灯）、Modulino Buttons（A B C）、Modulino Distance（ToF）。
// 静音开关接 D2 到 GND（拨到 GND = 静音），没接就当没静音。
//
// 烧录：Arduino IDE 选 UNO Q，装 Modulino 库；或者 arduino-cli compile -b arduino:zephyr:unoq（看 README）。

#include <Modulino.h>

#define QING_LINK Serial2       // 到 Linux 的那条线。调试时改成 Serial 走 USB 看。
#define QING_BAUD 115200
#define MUTE_PIN 2              // 静音开关：接地 = 静音
#define NUM_LEDS 8

ModulinoPixels   leds;
ModulinoButtons  buttons;
ModulinoDistance tof;
bool haveButtons = false, haveDistance = false;

// ---- 状态 ----
enum Ring { IDLE, LISTENING, THINKING, WORKING, NEEDSYOU, MUTED };
Ring ring = IDLE;
uint8_t bright = 60;            // 0..100（Modulino 的亮度单位）
unsigned long blinkUntil = 0;   // BLINK：到这个时刻之前全亮白
bool manualLed[NUM_LEDS];       // LED i rrggbb 调试：手动点亮，下一次 RING 清掉
uint32_t manualRgb[NUM_LEDS];

// 函数原型写在这里。Arduino 的构建器自己也会生成，但它的 ctags 只有 x86 的，
// Apple Silicon 上换成别的 ctags 就生成错。写明了它就不再生成。
void sendHello();
Ring ringFromName(const char* s);
void handleLine(char* line);
void pollLink();
void paint(unsigned long now);
void pollButtons(unsigned long now);
void pollMute(unsigned long now);
void pollDistance(unsigned long now);

// ---- 串口收 ----
char lineBuf[64];
uint8_t lineLen = 0;

void sendHello() {
  QING_LINK.print("HELLO v1 leds=");
  QING_LINK.print(NUM_LEDS);
  QING_LINK.print(" buttons=");
  QING_LINK.println(haveButtons ? 3 : 0);
}

Ring ringFromName(const char* s) {
  if (!strcmp(s, "idle")) return IDLE;
  if (!strcmp(s, "listening")) return LISTENING;
  if (!strcmp(s, "thinking")) return THINKING;
  if (!strcmp(s, "working")) return WORKING;
  if (!strcmp(s, "needsyou")) return NEEDSYOU;
  if (!strcmp(s, "muted")) return MUTED;
  return ring;  // 不认识就不变
}

void handleLine(char* line) {
  // 去掉 \r 和两头空白
  while (*line == ' ' || *line == '\r') line++;
  char* end = line + strlen(line);
  while (end > line && (end[-1] == ' ' || end[-1] == '\r')) *--end = 0;
  if (!*line) return;

  char* arg = strchr(line, ' ');
  if (arg) *arg++ = 0;

  if (!strcmp(line, "HELLO")) {
    sendHello();
  } else if (!strcmp(line, "PING")) {
    QING_LINK.println("PONG");
  } else if (!strcmp(line, "RING") && arg) {
    ring = ringFromName(arg);
    memset(manualLed, 0, sizeof manualLed);
  } else if (!strcmp(line, "BLINK")) {
    blinkUntil = millis() + 150;
  } else if (!strcmp(line, "BRIGHT") && arg) {
    long b = atol(arg);           // 协议里是 0..255
    if (b < 0) b = 0;
    if (b > 255) b = 255;
    bright = (uint8_t)(b * 100 / 255);
  } else if (!strcmp(line, "LED") && arg) {
    char* hex = strchr(arg, ' ');
    if (hex) {
      *hex++ = 0;
      int i = atoi(arg);
      if (i >= 0 && i < NUM_LEDS) {
        manualLed[i] = true;
        manualRgb[i] = strtoul(hex, nullptr, 16);
      }
    }
  }
  // 别的不认识：不理
}

void pollLink() {
  while (QING_LINK.available()) {
    char c = (char)QING_LINK.read();
    if (c == '\n') {
      lineBuf[lineLen] = 0;
      handleLine(lineBuf);
      lineLen = 0;
    } else if (lineLen < sizeof lineBuf - 1) {
      lineBuf[lineLen++] = c;
    } else {
      lineLen = 0;  // 太长了，扔掉
    }
  }
}

// ---- 灯环动画 ----
// 每个状态一种“动法”；颜色和核心终端上的一样：息灰、听白、想蓝、做青、问黄、静红。
void paint(unsigned long now) {
  uint8_t ph = (now / 16) & 0xFF;             // 慢相位
  uint8_t pulse = (ph < 128) ? ph * 2 : (255 - ph) * 2;   // 三角波 0..255..0
  int chase = (now / 90) % NUM_LEDS;

  for (int i = 0; i < NUM_LEDS; i++) {
    uint8_t r = 0, g = 0, b = 0;
    uint8_t lvl = bright;
    if (now < blinkUntil) {
      r = g = b = 255;
    } else if (manualLed[i]) {
      r = manualRgb[i] >> 16; g = manualRgb[i] >> 8; b = manualRgb[i];
    } else switch (ring) {
      case IDLE:        // 一颗暖灯慢慢呼吸
        if (i == 0) { r = 255; g = 120; b = 40; lvl = 2 + pulse / 32; } else lvl = 0;
        break;
      case LISTENING:   // 全白，轻轻呼吸
        r = g = b = 255; lvl = bright / 2 + (uint16_t)bright * pulse / 512;
        break;
      case THINKING:    // 蓝色一个点转
        b = 255; g = 80; lvl = (i == chase) ? bright : (i == (chase + NUM_LEDS - 1) % NUM_LEDS ? bright / 4 : 0);
        break;
      case WORKING:     // 青色两个点对转
        g = 220; b = 255; lvl = (i == chase || i == (chase + NUM_LEDS / 2) % NUM_LEDS) ? bright : 0;
        break;
      case NEEDSYOU:    // 全黄，明显地一闪一闪：要你了
        r = 255; g = 170; lvl = (pulse > 128) ? bright : bright / 6;
        break;
      case MUTED:       // 一颗红灯常亮
        if (i == 0) { r = 255; lvl = bright / 3; } else lvl = 0;
        break;
    }
    leds.set(i, ModulinoColor(r, g, b), lvl);
  }
  leds.show();
}

// ---- 输入 ----
const char BTN_NAME[3] = { 'A', 'B', 'C' };
bool btnDown[3];
unsigned long btnSince[3];
bool btnHeldSent[3];

void pollButtons(unsigned long now) {
  if (!haveButtons) return;
  if (buttons.update()) {
    for (int i = 0; i < 3; i++) {
      bool down = buttons.isPressed(i) == HIGH;
      if (down != btnDown[i]) {
        btnDown[i] = down;
        btnSince[i] = now;
        btnHeldSent[i] = false;
        QING_LINK.print("BTN "); QING_LINK.print(BTN_NAME[i]); QING_LINK.println(down ? " DOWN" : " UP");
      }
    }
    buttons.setLeds(btnDown[0], btnDown[1], btnDown[2]);  // 按下去键上的小灯亮，手感
  }
  for (int i = 0; i < 3; i++) {
    if (btnDown[i] && !btnHeldSent[i] && now - btnSince[i] > 800) {
      btnHeldSent[i] = true;
      QING_LINK.print("BTN "); QING_LINK.print(BTN_NAME[i]); QING_LINK.println(" HOLD");
    }
  }
}

int muteState = -1;
unsigned long muteChangedAt = 0;

void pollMute(unsigned long now) {
  int raw = digitalRead(MUTE_PIN) == LOW ? 1 : 0;   // 接地 = 静音
  static int lastRaw = -1;
  if (raw != lastRaw) { lastRaw = raw; muteChangedAt = now; }
  if (raw != muteState && now - muteChangedAt > 30) {   // 去抖 30 ms
    muteState = raw;
    QING_LINK.print("MUTE "); QING_LINK.println(muteState);
  }
}

int lastCm = -1;
unsigned long lastDistAt = 0;

void pollDistance(unsigned long now) {
  if (!haveDistance || now - lastDistAt < 100) return;
  lastDistAt = now;
  if (!tof.available()) return;
  int cm = (int)(tof.get() / 10.0f);
  if (cm > 400) cm = 400;
  // 变了 5 cm 以上才报，别刷屏；核心那边再按 near_cm 判“有人走近”。
  if (lastCm < 0 || abs(cm - lastCm) >= 5) {
    lastCm = cm;
    QING_LINK.print("DIST "); QING_LINK.println(cm);
  }
}

// ---- 主程序 ----
void setup() {
  QING_LINK.begin(QING_BAUD);
  pinMode(MUTE_PIN, INPUT_PULLUP);

  Modulino.begin();            // UNO Q 上默认 Wire1（Qwiic 口）
  leds.begin();
  haveButtons = buttons.begin();
  haveDistance = tof.begin();

  delay(50);
  sendHello();                 // 上电说一声；Linux 那头起来以后还会再问一遍
}

void loop() {
  unsigned long now = millis();
  pollLink();
  pollButtons(now);
  pollMute(now);
  pollDistance(now);

  static unsigned long lastPaint = 0;
  if (now - lastPaint >= 20) {   // 50 fps 够了
    lastPaint = now;
    paint(now);
  }
}
