// 擎 · MCU 端固件（Arduino UNO Q 上的 STM32U585）
//
// 它管实时的东西：灯环、按键、旋钮、静音开关、距离传感器。核心（Linux 那边的 qing）
// 只告诉它“现在是什么状态”，灯怎么画它自己定，核心忙着的时候灯也不卡。
//
// 线：UNO Q 的 MPU（Linux）和 MCU 之间有一条专用串口——Linux 侧 /dev/ttyHS1，MCU 侧 Serial2
// （LPUART1）。Arduino 官方 Linux 上这条线被 Router Bridge 占着；我们自己的 Linux 没有那个东西，
// 这条线就是桥。波特率 115200，一行一条 ASCII，`\n` 结尾（协议见 crates/qbridge/src/lib.rs）。
//
// 硬件：Qwiic 口串着 Modulino Pixels（8 颗灯）、Buttons（A B C）、Knob（旋钮）、Distance（ToF）。
// 哪块没接都行。静音开关接 D2 到 GND（拨到 GND = 静音），没接就当没静音。
//
// 三块小板子怎么用（2026-10-23 dragon 定的）：
// - 灯环：核心闲着时是氛围灯（三种风格），核心在听、在想、在做、要你确认、静音时换成状态灯。
// - A B C 短按：核心的实体键（确认、以后都允许、取消·静音），松手时报。
//   长按一秒：换氛围灯风格 1 2 3，只在本地，不报。
// - 旋钮：转是喇叭音量，报 `KNOB +n` / `KNOB -n`（几格，顺时针为正），核心调（2026-10-27 dragon 改的）。
//   点一下（一秒内松开、按着时没转）报 `KNOB CLICK`，核心开始听，在听时就是说完了。按住三秒报 `KNOB HOLD`，核心全部停下。
//
// 烧录：看 README。一定要带 --board-options wait_linux_boot=no：默认它等 Linux 拉高一根线才跑，擎不拉。
// 不要用 delay()：这块板子上它会醒得很晚（README「坑」）。要等就看 millis()。

#include <Modulino.h>

#define QING_LINK Serial2       // 到 Linux 的那条线
#define QING_BAUD 115200
#define MUTE_PIN 2              // 静音开关：接地 = 静音
#define NUM_LEDS 8
#define HOLD_MS 1000            // 按键按这么久算长按
#define HALT_MS 3000            // 旋钮按这么久算全部停下

ModulinoPixels   leds;
ModulinoButtons  buttons;
ModulinoKnob     knob;
ModulinoDistance tof;
bool haveButtons = false, haveKnob = false, haveDistance = false;

// ---- 状态 ----
enum Ring { IDLE, LISTENING, THINKING, WORKING, NEEDSYOU, MUTED };
Ring ring = IDLE;
uint8_t bright = 40;            // 0..100（Modulino 的亮度单位）
uint8_t style = 0;              // 氛围灯风格 0..2，长按 A B C 换
unsigned long blinkUntil = 0;   // BLINK：到这个时刻之前全亮白

// 函数原型写在这里。Arduino 的构建器自己也会生成，但它的 ctags 只有 x86 的，
// Apple Silicon 上换成别的 ctags 就生成错。写明了它就不再生成。
void setup();
void loop();
void sendHello();
Ring ringFromName(const char* s);
void handleLine(char* line);
void pollLink();
void ambient(int i, unsigned long now, uint8_t& r, uint8_t& g, uint8_t& b, uint8_t& lvl);
void paint(unsigned long now);
void pollButtons(unsigned long now);
void pollKnob(unsigned long now);
void pollMute(unsigned long now);
void pollDistance(unsigned long now);

// ---- 串口收 ----
char lineBuf[64];
uint8_t lineLen = 0;

void sendHello() {
  QING_LINK.print("HELLO v1 leds=");
  QING_LINK.print(NUM_LEDS);
  QING_LINK.print(" buttons=");
  QING_LINK.print(haveButtons ? 3 : 0);
  QING_LINK.print(" knob=");
  QING_LINK.println(haveKnob ? 1 : 0);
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
  } else if (!strcmp(line, "BLINK")) {
    blinkUntil = millis() + 150;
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

// ---- 灯环 ----
// 氛围灯三种：0 暖光呼吸，1 彩虹慢转，2 烛光摇曳。
uint8_t flicker[NUM_LEDS];
unsigned long flickerAt = 0;

void ambient(int i, unsigned long now, uint8_t& r, uint8_t& g, uint8_t& b, uint8_t& lvl) {
  switch (style) {
    case 0: {   // 暖光呼吸：全部一起，4 秒一个来回
      uint16_t ph = (now / 8) % 512;
      uint16_t tri = ph < 256 ? ph : 511 - ph;            // 0..255..0
      r = 255; g = 140; b = 50;
      lvl = (uint16_t)bright * (64 + tri * 3 / 4) / 256;
      break;
    }
    case 1: {   // 彩虹慢转：色相沿着灯环走，8 秒一圈
      uint16_t hue = ((now / 31) + i * 96) % 768;          // 三段：红→绿→蓝→红
      uint8_t x = hue % 256;
      if (hue < 256)      { r = 255 - x; g = x;       b = 0; }
      else if (hue < 512) { r = 0;       g = 255 - x; b = x; }
      else                { r = x;       g = 0;       b = 255 - x; }
      lvl = bright;
      break;
    }
    default: {  // 烛光：每颗灯自己随机地明暗，80 ms 换一次
      r = 255; g = 100; b = 20;
      lvl = (uint16_t)bright * flicker[i] / 255;
      break;
    }
  }
}

void paint(unsigned long now) {
  if (style == 2 && now - flickerAt >= 80) {
    flickerAt = now;
    for (int i = 0; i < NUM_LEDS; i++) {
      int v = flicker[i] + random(-60, 61);
      flicker[i] = v < 90 ? 90 : v > 255 ? 255 : v;
    }
  }
  uint8_t ph = (now / 16) & 0xFF;                           // 慢相位
  uint8_t pulse = (ph < 128) ? ph * 2 : (255 - ph) * 2;     // 三角波 0..255..0
  int chase = (now / 90) % NUM_LEDS;

  for (int i = 0; i < NUM_LEDS; i++) {
    uint8_t r = 0, g = 0, b = 0;
    uint8_t lvl = bright;
    if (now < blinkUntil) {
      r = g = b = 255;
    } else switch (ring) {
      case IDLE:        // 闲着：氛围灯
        ambient(i, now, r, g, b, lvl);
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
      case NEEDSYOU:    // 全黄，明显地一闪一闪：要你了。亮度调到最低也看得见。
        r = 255; g = 170; lvl = (pulse > 128) ? max(bright, (uint8_t)20) : bright / 6;
        break;
      case MUTED:       // 一颗红灯常亮
        if (i == 0) { r = 255; lvl = max(bright / 3, 5); } else lvl = 0;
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
bool btnLong[3];

// 短按松手时报 DOWN 再报 UP：按下那一刻还不知道是不是长按，长按不能先触发核心的键。
void pollButtons(unsigned long now) {
  if (!haveButtons) return;
  if (buttons.update()) {
    for (int i = 0; i < 3; i++) {
      bool down = buttons.isPressed(i) == HIGH;
      if (down == btnDown[i]) continue;
      btnDown[i] = down;
      if (down) {
        btnSince[i] = now;
        btnLong[i] = false;
      } else if (!btnLong[i]) {
        QING_LINK.print("BTN "); QING_LINK.print(BTN_NAME[i]); QING_LINK.println(" DOWN");
        QING_LINK.print("BTN "); QING_LINK.print(BTN_NAME[i]); QING_LINK.println(" UP");
      }
    }
    buttons.setLeds(btnDown[0], btnDown[1], btnDown[2]);  // 按下去键上的小灯亮，手感
  }
  for (int i = 0; i < 3; i++) {
    if (btnDown[i] && !btnLong[i] && now - btnSince[i] >= HOLD_MS) {
      btnLong[i] = true;
      style = i;
      blinkUntil = now + 150;   // 闪一下：换好了
    }
  }
}

int16_t knobPos = 0;
bool knobDown = false, knobHaltSent = false, knobTurned = false;
unsigned long knobSince = 0, knobAt = 0;

// 转了几格报给核心（喇叭音量）。位置是 16 位计数，相减自己处理回绕。正负哪边是顺时针上板对过。
// 20 ms 读一次，转得快的一次报几格，不一格一行刷串口。
void pollKnob(unsigned long now) {
  if (!haveKnob || now - knobAt < 20) return;   // 走 I2C，20 ms 读一次够了
  knobAt = now;
  int16_t pos = knob.get();
  bool down = knob.isPressed();
  int16_t delta = (int16_t)(pos - knobPos);
  if (delta != 0) {
    knobPos = pos;
    QING_LINK.print("KNOB ");
    if (delta > 0) QING_LINK.print("+");
    QING_LINK.println(delta);
    if (knobDown) knobTurned = true;
  }
  if (down != knobDown) {
    // 松手：按得短、中间没转，算点一下。
    if (!down && !knobHaltSent && !knobTurned && now - knobSince < HOLD_MS) QING_LINK.println("KNOB CLICK");
    knobDown = down;
    knobSince = now;
    knobHaltSent = false;
    knobTurned = false;
  }
  if (knobDown && !knobHaltSent && now - knobSince >= HALT_MS) {
    knobHaltSent = true;
    QING_LINK.println("KNOB HOLD");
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
  Modulino.begin();            // UNO Q 上默认 Wire1（Qwiic 口）
  leds.begin();
  haveButtons = buttons.begin();
  haveKnob = knob.begin();
  if (haveKnob) knobPos = knob.get();
  haveDistance = tof.begin();
  pinMode(MUTE_PIN, INPUT_PULLUP);
  for (int i = 0; i < NUM_LEDS; i++) flicker[i] = 200;
  sendHello();                 // 上电说一声；Linux 那头起来以后还会再问一遍
}

void loop() {
  unsigned long now = millis();
  pollLink();
  pollButtons(now);
  pollKnob(now);
  pollMute(now);
  pollDistance(now);

  static unsigned long lastPaint = 0;
  if (now - lastPaint >= 20) {   // 50 fps 够了
    lastPaint = now;
    paint(now);
  }
}
