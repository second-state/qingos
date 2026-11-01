// 小黄鸭 MCU 固件的全部代码。说明在 qduck.ino。
// 写成 .cpp：Arduino 的构建器不给 .cpp 生成函数原型（Mac 上它的 ctags 生成错，firmware/qmcu/README.md）。

#include <Arduino.h>
#include <Modulino.h>
#include <Wire.h>
#include <math.h>
#include <stdarg.h>
#include <string.h>
#include <stm32u5xx.h>
#include <zephyr/irq.h>
#include <zephyr/kernel.h>

#define LINK Serial2
#define SERVO Serial1
static const uint32_t LINK_BAUD = 2000000;
static const uint32_t SERVO_BAUD = 1000000;
static const uint32_t TICK_US = 10000;            // 100 Hz
static const uint32_t TARGET_TIMEOUT_US = 500000; // 这么久没目标就放松
static const uint32_t IMU_STALE_US = 100000;      // IMU 这么久没新数就算读不到
static const uint32_t SERVO_REPLY_US = 6000;      // 等 15 个舵机回话最多这么久
static const uint32_t HALT_MS = 3000;             // 按住一个键这么久：全部停下
static const uint32_t HEALTH_TICKS = 100;         // 每秒报一次舵机的体况
// 舵机太热就放松，凉到 COOL_C 以下再听目标。鸭子 app 在 60°C 先坐下（apps/duck/src/control.rs）；这里是第二道。
// 舵机自己还有过热卸力（开关在它的 EEPROM 里，出厂系统上 XGO 的工具能开）。到货后对着真舵机调。
static const uint8_t HOT_C = 65, COOL_C = 55;

static const uint8_t N = 15;
static const uint8_t MOUTH = 14;
// 策略的顺序（第 15 个是嘴）对应的舵机号。
static const uint8_t IDS[N] = {10, 11, 12, 13, 14, 30, 31, 32, 33, 20, 21, 22, 23, 24, 34};
static const float SIGN = -1.0f;                  // UNO Q 上 15 个舵机方向都是负的
static const int32_t CENTER = 2047;
static const float RAD_PER_STEP = 2.0f * (float)M_PI / 4095.0f;
static const float RAD_S_PER_UNIT = 50.0f * 2.0f * (float)M_PI / 4096.0f;  // 速度：一个单位 50 步/秒

// 舵机的寄存器
static const uint8_t ADDR_TORQUE = 40;
static const uint8_t ADDR_GOAL = 0x2A;
static const uint8_t ADDR_PRESENT = 0x38;         // 位置 2 + 速度 2 + 负载 2 + 电压 1（0.1 伏）+ 温度 1（°C）
static const uint8_t PRESENT_LEN = 8;              // 照飞特 STS 系列的寄存器表；XGO 只读前 6 个，到货核对
static const uint8_t ADDR_TEMP_KP = 50, ADDR_TEMP_KD = 51;
static const uint8_t MOUTH_KP = 10, MOUTH_KD = 20;  // 嘴临时用的增益，别的舵机用它们自己存的
// 中位校准（飞特的 0x0B 指令）：舵机把现在的位置记成 2048，存进自己的 EEPROM。和 XGO 一样连发五次，等 0.1 秒再看读数。
static const uint8_t INST_MID = 0x0B;
static const uint8_t CENTER_REPEATS = 5, CENTER_SETTLE_TICKS = 10;
static const int32_t CENTER_SLACK = 10;           // 校准完读数离中位这么多步以内算好了（约 0.9°）

// 帧
static const uint8_t SYNC0 = 0xA5, SYNC1 = 0x5A;
static const uint8_t CH_SYSTEM = 0, CH_APP = 1;
static const uint16_t FRAME_MAX = 1024;

void setup();
void loop();
static void enableFifo(USART_TypeDef* port);

// ---- 和 MPU 之间的帧 ----

static struct k_mutex linkMu;

static uint16_t crc16(uint16_t crc, const uint8_t* p, size_t n) {
  while (n--) {
    crc ^= (uint16_t)(*p++) << 8;
    for (int i = 0; i < 8; i++) crc = (crc & 0x8000) ? (crc << 1) ^ 0x1021 : crc << 1;
  }
  return crc;
}

static void sendFrame(uint8_t chan, const uint8_t* payload, uint16_t len) {
  uint8_t head[5] = {SYNC0, SYNC1, chan, (uint8_t)(len & 0xFF), (uint8_t)(len >> 8)};
  uint16_t crc = crc16(0xFFFF, head + 2, 3);
  crc = crc16(crc, payload, len);
  uint8_t tail[2] = {(uint8_t)(crc & 0xFF), (uint8_t)(crc >> 8)};
  k_mutex_lock(&linkMu, K_FOREVER);
  LINK.write(head, 5);
  LINK.write(payload, len);
  LINK.write(tail, 2);
  k_mutex_unlock(&linkMu);
}

static void sendLine(const char* s) { sendFrame(CH_SYSTEM, (const uint8_t*)s, strlen(s)); }

static void note(const char* fmt, ...) {
  char buf[120] = "LOG ";
  va_list ap;
  va_start(ap, fmt);
  vsnprintf(buf + 4, sizeof buf - 4, fmt, ap);
  va_end(ap);
  sendLine(buf);
}

// ---- 共享的状态 ----

struct Target {
  bool have, on;
  uint32_t atUs;
  float q[N];
};
static Target target = {};
static struct k_mutex targetMu;

struct Imu {
  uint32_t seq, atUs;
  float acc[3], gyro[3];   // 躯干坐标：比力 米/秒²，角速度 弧度/秒
};
static Imu imu = {};
static struct k_mutex imuMu;

// 灯和键归 loop()（Wire1），环状态由收帧的线程写。
enum Ring { IDLE, LISTENING, THINKING, WORKING, NEEDSYOU, MUTED };
static volatile Ring ring = IDLE;
static volatile uint32_t blinkUntil = 0;
static volatile bool helloAsked = true;   // 开机先报一次 HELLO
static volatile int8_t centerAsked = -1;  // app 要校准中位的关节，收帧的线程写，控制线程取
static bool haveButtons = false, havePixels = false;

// ---- 舵机（飞特 SCS 协议）----

static void scsWrite(uint8_t id, uint8_t inst, const uint8_t* data, uint8_t len) {
  uint8_t buf[6 + 2 + N * 7];
  buf[0] = 0xFF;
  buf[1] = 0xFF;
  buf[2] = id;
  buf[3] = len + 2;
  buf[4] = inst;
  uint8_t sum = id + buf[3] + inst;
  for (uint8_t i = 0; i < len; i++) {
    buf[5 + i] = data[i];
    sum += data[i];
  }
  buf[5 + len] = ~sum;
  SERVO.write(buf, 6 + len);
}

static void scsWriteByte(uint8_t id, uint8_t addr, uint8_t v) {
  const uint8_t d[2] = {addr, v};
  scsWrite(id, 0x03, d, 2);
}

static void setTorque(bool on) {
  scsWriteByte(0xFE, ADDR_TORQUE, on ? 1 : 0);
  SERVO.flush();
}

static void setMouthGains() {
  scsWriteByte(IDS[MOUTH], ADDR_TEMP_KP, MOUTH_KP);
  SERVO.flush();
  scsWriteByte(IDS[MOUTH], ADDR_TEMP_KD, MOUTH_KD);
  SERVO.flush();
}

static uint16_t toSteps(float rad) {
  int32_t p = CENTER + (int32_t)lroundf(rad / RAD_PER_STEP * SIGN);
  return p < 0 ? 0 : p > 4095 ? 4095 : (uint16_t)p;
}

// 一条同步写：15 个舵机的目标位置（时间、速度写 0：最快）。
static void writeGoals(const float* q) {
  uint8_t d[2 + N * 7];
  d[0] = ADDR_GOAL;
  d[1] = 6;
  for (uint8_t i = 0; i < N; i++) {
    uint16_t p = toSteps(q[i]);
    uint8_t* o = d + 2 + i * 7;
    o[0] = IDS[i];
    o[1] = p & 0xFF;
    o[2] = p >> 8;
    o[3] = o[4] = o[5] = o[6] = 0;
  }
  scsWrite(0xFE, 0x83, d, sizeof d);
  SERVO.flush();
}

// 读回来的
static float q[N], dq[N];
static uint8_t tempC[N], voltDv[N], errs[N];
static uint16_t seen;   // 这一轮回了话的舵机，一位一个

static int indexOf(uint8_t id) {
  for (int i = 0; i < N; i++)
    if (IDS[i] == id) return i;
  return -1;
}

// 收舵机的回话：FF FF 号 长度 错误 数据… 校验。只认 8 字节的状态（位置、速度、负载、电压、温度）。
// 带错误的也收：舵机过热、过流时错误字节不是 0，丢掉它就看不出是哪个出了事。
static uint8_t rx[16], rxLen = 0;

static void parseServo() {
  while (SERVO.available()) {
    uint8_t c = SERVO.read();
    if (rxLen < 2) {
      rx[rxLen] = c;
      rxLen = c == 0xFF ? rxLen + 1 : 0;
      continue;
    }
    rx[rxLen++] = c;
    if (rxLen == 4 && (rx[3] < 2 || rx[3] > 10)) { rxLen = 0; continue; }
    if (rxLen >= 4 && rxLen == 4 + rx[3]) {
      uint8_t sum = 0;
      for (uint8_t i = 2; i < rxLen - 1; i++) sum += rx[i];
      int i = indexOf(rx[2]);
      if ((uint8_t)~sum == rx[rxLen - 1] && rx[3] == PRESENT_LEN + 2 && i >= 0) {
        int16_t pos = (int16_t)(rx[5] | (rx[6] << 8));
        uint16_t v = rx[7] | (rx[8] << 8);
        int32_t speed = v & 0x7FFF;   // 第 15 位是方向，不是补码
        if (v & 0x8000) speed = -speed;
        q[i] = (float)(pos - CENTER) * RAD_PER_STEP * SIGN;
        dq[i] = (float)speed * RAD_S_PER_UNIT * SIGN;
        voltDv[i] = rx[11];
        tempC[i] = rx[12];
        errs[i] = rx[4];
        seen |= 1u << i;
      }
      rxLen = 0;
    }
  }
}

// 同步读：一条命令，15 个舵机挨个回。
static void readServos() {
  while (SERVO.available()) SERVO.read();
  rxLen = 0;
  seen = 0;
  uint8_t d[2 + N];
  d[0] = ADDR_PRESENT;
  d[1] = PRESENT_LEN;
  for (uint8_t i = 0; i < N; i++) d[2 + i] = IDS[i];
  scsWrite(0xFE, 0x82, d, sizeof d);
  SERVO.flush();
  uint32_t start = micros();
  while ((uint32_t)(micros() - start) < SERVO_REPLY_US && seen != (1u << N) - 1) {
    parseServo();
    k_sleep(K_USEC(100));
  }
  parseServo();
}

// ---- IMU（QMI8658）----

static uint8_t qmiAddr = 0;

static bool qmiWrite(uint8_t reg, uint8_t v) {
  Wire.beginTransmission(qmiAddr);
  Wire.write(reg);
  Wire.write(v);
  return Wire.endTransmission() == 0;
}

static bool qmiRead(uint8_t reg, uint8_t* buf, uint8_t n) {
  Wire.beginTransmission(qmiAddr);
  Wire.write(reg);
  if (Wire.endTransmission(false) != 0) return false;
  if (Wire.requestFrom((int)qmiAddr, (int)n) != n) return false;
  for (uint8_t i = 0; i < n; i++) buf[i] = Wire.read();
  return true;
}

static bool initImu() {
  qmiAddr = 0;
  static const uint8_t ADDRS[2] = {0x6A, 0x6B};
  for (uint8_t a : ADDRS) {
    qmiAddr = a;
    uint8_t who = 0;
    if (qmiRead(0x00, &who, 1) && who == 0x05) break;
    qmiAddr = 0;
  }
  if (!qmiAddr) return false;
  // 复位（MCU 重启时 IMU 没断电，配置还在），再配：加速度 ±2 g，角速度 ±1024 °/s，不开低通。
  if (!qmiWrite(0x60, 0xB0)) return false;
  k_msleep(20);
  uint8_t r = 0;
  if (!qmiRead(0x4D, &r, 1) || r != 0x80) return false;
  if (!qmiWrite(0x08, 0x00) || !qmiWrite(0x02, 0x40) || !qmiWrite(0x03, 0x04) || !qmiWrite(0x04, 0x64) ||
      !qmiWrite(0x06, 0x00) || !qmiWrite(0x08, 0x03))
    return false;
  k_msleep(250);
  return true;
}

// 芯片的轴换到躯干坐标：芯片的 y、z、x 是躯干的 x（前）、y（左）、z（上）。加速度计量的是比力，站着 z 是 +9.8。
// 和 XGO 运行时一样（它在固件和主机两头各换一次，合起来是这样）。
static bool readImu(Imu& out) {
  uint8_t d[12];
  if (!qmiRead(0x35, d, 12)) return false;
  int16_t v[6];
  for (int i = 0; i < 6; i++) v[i] = (int16_t)(d[2 * i] | (d[2 * i + 1] << 8));
  const float A = 9.8f / 16384.0f, G = (float)M_PI / 180.0f / 32.0f;
  out.acc[0] = v[1] * A;
  out.acc[1] = v[2] * A;
  out.acc[2] = v[0] * A;
  out.gyro[0] = v[4] * G;
  out.gyro[1] = v[5] * G;
  out.gyro[2] = v[3] * G;
  return true;
}

K_THREAD_STACK_DEFINE(imuStack, 2048);
static struct k_thread imuThread;

static void imuTask(void*, void*, void*) {
  bool ok = false;
  uint32_t fails = 0, deadline = micros();
  for (;;) {
    if (!ok) {
      ok = initImu();
      if (!ok) {
        note("IMU 没找到，一秒后再试");
        k_msleep(1000);
        deadline = micros();
        continue;
      }
      note("IMU 在 0x%02X", qmiAddr);
    }
    Imu s;
    if (readImu(s)) {
      fails = 0;
      k_mutex_lock(&imuMu, K_FOREVER);
      s.seq = imu.seq + 1;
      s.atUs = micros();
      imu = s;
      k_mutex_unlock(&imuMu);
    } else if (++fails >= 3) {
      ok = false;
      note("IMU 连读三次失败，重新配");
    }
    deadline += TICK_US;
    int32_t left = (int32_t)(deadline - micros());
    if (left > 0) k_sleep(K_USEC(left));
    else deadline = micros();
  }
}

// ---- 控制：100 Hz ----

K_THREAD_STACK_DEFINE(controlStack, 4096);
static struct k_thread controlThread;

static void putU32(uint8_t*& p, uint32_t v) {
  memcpy(p, &v, 4);
  p += 4;
}
static void putF(uint8_t*& p, float v) {
  memcpy(p, &v, 4);
  p += 4;
}

// 校准的结果回给 app：类型 4、关节、1 好了 / 0 没做成。
static void centerDone(int j, bool ok) {
  const uint8_t b[3] = {4, (uint8_t)j, (uint8_t)(ok ? 1 : 0)};
  sendFrame(CH_APP, b, 3);
  note(ok ? "%d 号舵机中位校准好了" : "%d 号舵机没校准成", IDS[j]);
}

// 体况回给 app：类型 5、温度 15、电压 15、错误 15。这一秒没回话的三项都是 0。
static void sendHealth() {
  uint8_t b[1 + 3 * N];
  b[0] = 5;
  for (int i = 0; i < N; i++) {
    bool got = seen & (1u << i);
    b[1 + i] = got ? tempC[i] : 0;
    b[1 + N + i] = got ? voltDv[i] : 0;
    b[1 + 2 * N + i] = got ? errs[i] : 0;
  }
  sendFrame(CH_APP, b, sizeof b);
}

static void controlTask(void*, void*, void*) {
  SERVO.begin(SERVO_BAUD);
  enableFifo(reinterpret_cast<USART_TypeDef*>(DT_REG_ADDR(DT_PHANDLE_BY_IDX(DT_PATH(zephyr_user), serials, 0))));
  for (int i = 0; i < 3; i++) {
    setTorque(false);
    k_msleep(5);
  }
  bool on = false, wasOn = true, hot = false;
  uint32_t seq = 0, deadline = micros(), lastNote = 0, ticks = 0;
  uint16_t lastSeen = 0xFFFF;
  int centering = -1;
  uint8_t centerStep = 0;
  for (;;) {
    uint32_t now = micros();
    Imu im;
    k_mutex_lock(&imuMu, K_FOREVER);
    im = imu;
    k_mutex_unlock(&imuMu);
    bool imuOk = im.seq > 0 && (uint32_t)(now - im.atUs) < IMU_STALE_US;

    Target t;
    k_mutex_lock(&targetMu, K_FOREVER);
    t = target;
    k_mutex_unlock(&targetMu);
    bool fresh = t.have && (uint32_t)(now - t.atUs) < TARGET_TIMEOUT_US;
    bool want = t.on && fresh && imuOk && !hot;
    if (want && !on) setMouthGains();
    on = want;
    if (on) writeGoals(t.q);
    // 放松的时候每一轮都写一次「不用力」：舵机自己重启过也会跟上。
    if (on != wasOn || !on) setTorque(on);
    wasOn = on;

    // 中位校准：一个周期发一次 0x0B，舵机放松着才做；中途用了力就不做了。
    if (centering < 0 && centerAsked >= 0) {
      centering = centerAsked;
      centerAsked = -1;
      centerStep = 0;
    }
    bool centerCheck = false;
    if (centering >= 0) {
      if (on) {
        centerDone(centering, false);
        centering = -1;
      } else if (centerStep < CENTER_REPEATS) {
        scsWrite(IDS[centering], INST_MID, nullptr, 0);
        SERVO.flush();
        centerStep++;
      } else {
        centerCheck = ++centerStep >= CENTER_REPEATS + CENTER_SETTLE_TICKS;
      }
    }

    readServos();
    uint8_t hottest = 0;
    for (int i = 0; i < N; i++)
      if ((seen & (1u << i)) && tempC[i] > hottest) hottest = tempC[i];
    if (!hot && hottest >= HOT_C) {
      hot = true;
      note("舵机 %d°C，太热：放松，凉到 %d°C 以下再用力", hottest, COOL_C);
    } else if (hot && seen && hottest < COOL_C) {
      hot = false;
      note("舵机凉下来了（%d°C）", hottest);
    }
    if (++ticks % HEALTH_TICKS == 0) sendHealth();
    if (centerCheck) {
      bool ok = (seen & (1u << centering)) && fabsf(q[centering]) < CENTER_SLACK * RAD_PER_STEP;
      centerDone(centering, ok);
      centering = -1;
    }
    if (seen != lastSeen || (uint32_t)(now - lastNote) > 10000000) {
      if (seen != (1u << N) - 1) note("舵机只回了 %d 个（%04X）", __builtin_popcount(seen), seen);
      else if (lastSeen != seen) note("舵机 15 个都在");
      lastSeen = seen;
      lastNote = now;
    }

    // IMU 读不到就不发：app 那头 0.15 秒收不到传感器，自己放松、停下。
    if (imuOk) {
      uint8_t b[1 + 4 + 4 + 4 * (2 * N + 6) + 1];
      uint8_t* p = b;
      *p++ = 1;
      putU32(p, ++seq);
      putU32(p, micros());
      for (int i = 0; i < N; i++) putF(p, q[i]);
      for (int i = 0; i < N; i++) putF(p, dq[i]);
      for (int i = 0; i < 3; i++) putF(p, im.acc[i]);
      for (int i = 0; i < 3; i++) putF(p, im.gyro[i]);
      *p++ = (on ? 1 : 0) | (hot ? 2 : 0);
      sendFrame(CH_APP, b, p - b);
    }

    deadline += TICK_US;
    int32_t left = (int32_t)(deadline - micros());
    if (left > 0) k_sleep(K_USEC(left));
    else deadline = micros();
  }
}

// ---- 收帧 ----

K_THREAD_STACK_DEFINE(linkStack, 2048);
static struct k_thread linkThread;

static void gotTarget(const uint8_t* p, uint16_t len) {
  if (len != 2 + 4 * N || p[0] != 2) return;
  Target t;
  t.have = true;
  t.on = p[1] == 1;
  t.atUs = micros();
  for (int i = 0; i < N; i++) {
    memcpy(&t.q[i], p + 2 + 4 * i, 4);
    if (!isfinite(t.q[i])) return;
  }
  k_mutex_lock(&targetMu, K_FOREVER);
  target = t;
  k_mutex_unlock(&targetMu);
}

static void gotLine(char* s) {
  char* arg = strchr(s, ' ');
  if (arg) *arg++ = 0;
  if (!strcmp(s, "HELLO")) {
    helloAsked = true;
  } else if (!strcmp(s, "PING")) {
    sendLine("PONG");
  } else if (!strcmp(s, "BLINK")) {
    blinkUntil = millis() + 150;
  } else if (!strcmp(s, "RING") && arg) {
    static const char* names[] = {"idle", "listening", "thinking", "working", "needsyou", "muted"};
    for (int i = 0; i < 6; i++)
      if (!strcmp(arg, names[i])) ring = (Ring)i;
  }
}

static void linkTask(void*, void*, void*) {
  static uint8_t buf[5 + FRAME_MAX + 2];
  uint16_t n = 0, want = 0;
  for (;;) {
    while (LINK.available()) {
      uint8_t c = LINK.read();
      if (n == 0 && c != SYNC0) continue;
      if (n == 1 && c != SYNC1) {
        n = c == SYNC0 ? 1 : 0;
        continue;
      }
      buf[n++] = c;
      if (n == 5) {
        uint16_t len = buf[3] | (buf[4] << 8);
        if (len > FRAME_MAX) {
          n = 0;
          continue;
        }
        want = 5 + len + 2;
      }
      if (n >= 5 && n == want) {
        uint16_t len = want - 7;
        uint16_t crc = crc16(0xFFFF, buf + 2, 3 + len);
        if (crc == (uint16_t)(buf[want - 2] | (buf[want - 1] << 8))) {
          if (buf[2] == CH_APP && len == 2 && buf[5] == 3 && buf[6] < N) {
            centerAsked = (int8_t)buf[6];
          } else if (buf[2] == CH_APP) {
            gotTarget(buf + 5, len);
          } else if (buf[2] == CH_SYSTEM && len < 120) {
            char line[121];
            memcpy(line, buf + 5, len);
            line[len] = 0;
            gotLine(line);
          }
        }
        n = 0;
      }
    }
    k_sleep(K_USEC(500));
  }
}

// ---- UART 的 FIFO：2 Mbps 下 5 微秒来一个字节，不开 FIFO 会丢（XGO 的固件也这么开）----

static void enableFifo(USART_TypeDef* port) {
  unsigned key = irq_lock();
  uint32_t cr1 = port->CR1;
  port->CR1 = cr1 & ~USART_CR1_UE;
  port->CR1 = (cr1 & ~USART_CR1_UE) | USART_CR1_FIFOEN;
  port->ICR = USART_ICR_ORECF | USART_ICR_FECF | USART_ICR_NECF | USART_ICR_PECF;
  port->CR1 = cr1 | USART_CR1_FIFOEN;
  irq_unlock(key);
}

// ---- 键和灯（Wire1，loop() 里）----

ModulinoButtons buttons;
ModulinoPixels leds;

static void sendHello() {
  char s[48];
  snprintf(s, sizeof s, "HELLO v1 leds=%d buttons=%d knob=0", havePixels ? 8 : 0, haveButtons ? 3 : 0);
  sendLine(s);
}

static bool btnDown[3];
static uint32_t btnSince[3];
static bool btnHalted[3];

// 短按松手时报（和 qmcu 一样）；按住三秒报全部停下，松手就不再报键。
static void pollButtons(uint32_t now) {
  static const char NAME[3] = {'A', 'B', 'C'};
  if (!haveButtons) return;
  if (buttons.update()) {
    for (int i = 0; i < 3; i++) {
      bool down = buttons.isPressed(i) == HIGH;
      if (down == btnDown[i]) continue;
      btnDown[i] = down;
      if (down) {
        btnSince[i] = now;
        btnHalted[i] = false;
      } else if (!btnHalted[i]) {
        char s[16];
        snprintf(s, sizeof s, "BTN %c DOWN", NAME[i]);
        sendLine(s);
        snprintf(s, sizeof s, "BTN %c UP", NAME[i]);
        sendLine(s);
      }
    }
    buttons.setLeds(btnDown[0], btnDown[1], btnDown[2]);
  }
  for (int i = 0; i < 3; i++) {
    if (btnDown[i] && !btnHalted[i] && now - btnSince[i] >= HALT_MS) {
      btnHalted[i] = true;
      sendLine("HALT");
    }
  }
}

static void paint(uint32_t now) {
  if (!havePixels) return;
  uint8_t ph = (now / 16) & 0xFF;
  uint8_t pulse = ph < 128 ? ph * 2 : (255 - ph) * 2;
  int chase = (now / 90) % 8;
  for (int i = 0; i < 8; i++) {
    uint8_t r = 0, g = 0, b = 0, lvl = 30;
    if (now < blinkUntil) {
      r = g = b = 255;
    } else {
      switch (ring) {
        case IDLE: r = 255; g = 140; b = 50; lvl = 8; break;
        case LISTENING: r = g = b = 255; lvl = 15 + pulse / 16; break;
        case THINKING: g = 80; b = 255; lvl = i == chase ? 30 : 0; break;
        case WORKING: g = 220; b = 255; lvl = (i == chase || i == (chase + 4) % 8) ? 30 : 0; break;
        case NEEDSYOU: r = 255; g = 170; lvl = pulse > 128 ? 40 : 5; break;
        case MUTED: r = 255; lvl = i == 0 ? 10 : 0; break;
      }
    }
    leds.set(i, ModulinoColor(r, g, b), lvl);
  }
  leds.show();
}

void setup() {
  k_mutex_init(&linkMu);
  k_mutex_init(&targetMu);
  k_mutex_init(&imuMu);
  LINK.begin(LINK_BAUD);
  enableFifo(reinterpret_cast<USART_TypeDef*>(DT_REG_ADDR(ARDUINO_ROUTER_PHANDLE)));
  Wire.begin();
  Wire.setClock(400000);
  Modulino.begin();   // Wire1（Qwiic 口）
  haveButtons = buttons.begin();
  havePixels = leds.begin();
  k_thread_create(&controlThread, controlStack, K_THREAD_STACK_SIZEOF(controlStack), controlTask, nullptr, nullptr,
                  nullptr, 3, 0, K_NO_WAIT);
  k_thread_create(&imuThread, imuStack, K_THREAD_STACK_SIZEOF(imuStack), imuTask, nullptr, nullptr, nullptr, 4, 0,
                  K_NO_WAIT);
  k_thread_create(&linkThread, linkStack, K_THREAD_STACK_SIZEOF(linkStack), linkTask, nullptr, nullptr, nullptr, 5,
                  0, K_NO_WAIT);
}

void loop() {
  uint32_t now = millis();
  if (helloAsked) {
    helloAsked = false;
    sendHello();
  }
  pollButtons(now);
  static uint32_t paintedAt = 0;
  if (now - paintedAt >= 30) {
    paintedAt = now;
    paint(now);
  }
  k_msleep(5);   // loop() 在主线程，优先级比上面三个线程高：要让出来
}
