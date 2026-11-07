// 小黄鸭 MCU 固件的全部代码。说明在 qduck.ino。
// 写成 .cpp：Arduino 的构建器不给 .cpp 生成函数原型（Mac 上它的 ctags 生成错，firmware/qmcu/README.md）。

#include <Arduino.h>
#include <Modulino.h>
#include <VL53L1X.h>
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
static const uint8_t PRESENT_LEN = 8;              // 照飞特 STS 系列的寄存器表；XGO 11-05 起读前 7 个（到电压），不读温度。到货核对
static const uint8_t ADDR_TEMP_KP = 50, ADDR_TEMP_KD = 51;   // 正在用的增益（RAM）：飞特的表里没写，XGO 这么用
static const uint8_t MOUTH_KP = 10, MOUTH_KD = 20;  // 嘴临时用的增益，别的舵机用它们自己存的
// 舵机工具（照 XGO 的 scs_bus.h 和飞特 STS 的寄存器表）。EEPROM 的先把锁（55）写成 0，写完写回 1。
static const uint8_t ADDR_MODEL = 3, ADDR_ID = 5, ADDR_UNLOAD = 19, ADDR_KP = 21, ADDR_PROTECT_MA = 28;
static const uint8_t ADDR_LOCK = 55, ADDR_VOLT = 62;   // 62 电压、63 温度
static const uint8_t UNLOAD_ALL = 0x0D, UNLOAD_HEAT = 0x04;   // 电压、过热、过流都卸力 / 只管过热
static const uint8_t INST_PING = 0x01, INST_READ = 0x02;
static const uint8_t SCAN_PER_TICK = 6;           // 查总线：一个周期 ping 几个号
static const uint32_t TOOL_REPLY_US = 1000;       // 舵机工具等一个舵机回话最多这么久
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
static void pollBack();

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
static uint8_t toolAsked[6];              // app 要的舵机工具（类型 6 的内容，第一个是操作，0 是没有）
static struct k_mutex toolMu;
static bool haveButtons = false, havePixels = false;
static volatile int32_t xtalkAsked = -1;  // app 要的后面测距的串扰补偿（类型 9），收帧的线程写，IMU 的线程取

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

// 这次开机的增益：0 是不改，用舵机自己存的。嘴先有一份；app 改过的也在这里，每次用力前写一遍。
static uint8_t kp[N] = {}, kd[N] = {};

static void writeGains(int j) {
  const uint8_t d[3] = {ADDR_TEMP_KP, kp[j], kd[j]};
  scsWrite(IDS[j], 0x03, d, 3);
  SERVO.flush();
}

static void setGains() {
  for (int j = 0; j < N; j++)
    if (kp[j]) writeGains(j);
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
    pollBack();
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

// ---- 舵机工具 ----

// 等一个舵机的回话：FF FF 号 长度 错误 数据… 校验。拿到 n 个数据字节就好（ping 是 0 个）。
static bool scsReply(uint8_t id, uint8_t* out, uint8_t n) {
  uint8_t b[6 + 8];
  uint8_t got = 0;
  uint32_t start = micros();
  while ((uint32_t)(micros() - start) < TOOL_REPLY_US) {
    if (!SERVO.available()) continue;
    uint8_t c = SERVO.read();
    if (got < 2) {
      b[got] = c;
      got = c == 0xFF ? got + 1 : 0;
      continue;
    }
    b[got++] = c;
    if (got == 4 && (b[2] != id || b[3] != n + 2)) got = 0;
    if (got >= 4 && got == 4 + b[3]) {
      uint8_t sum = 0;
      for (uint8_t i = 2; i < got - 1; i++) sum += b[i];
      if ((uint8_t)~sum != b[got - 1]) return false;
      memcpy(out, b + 5, n);
      return true;
    }
  }
  return false;
}

static void drainServo() {
  while (SERVO.available()) SERVO.read();
}

static bool scsPing(uint8_t id) {
  drainServo();
  scsWrite(id, INST_PING, nullptr, 0);
  SERVO.flush();
  return scsReply(id, nullptr, 0);
}

static bool scsRead(uint8_t id, uint8_t addr, uint8_t* out, uint8_t n) {
  drainServo();
  const uint8_t d[2] = {addr, n};
  scsWrite(id, INST_READ, d, 2);
  SERVO.flush();
  return scsReply(id, out, n);
}

// 写 EEPROM：开锁、写、上锁。锁用 relock 这个号（改号以后是新号）。每步等 10 毫秒，舵机要时间写。
static void eepromWrite(uint8_t id, uint8_t addr, const uint8_t* v, uint8_t n, uint8_t relock) {
  scsWriteByte(id, ADDR_LOCK, 0);
  SERVO.flush();
  k_msleep(10);
  uint8_t d[1 + 4];
  d[0] = addr;
  memcpy(d + 1, v, n);
  scsWrite(id, 0x03, d, n + 1);
  SERVO.flush();
  k_msleep(10);
  scsWriteByte(relock, ADDR_LOCK, 1);
  SERVO.flush();
  k_msleep(10);
}

// 查总线：0–253 号，一个周期 ping 几个；回了话的记下。
static uint8_t scanAt = 0, scanFound[40], scanCount = 0;
static bool scanning = false;

static void scanStep(bool on) {
  uint8_t b[3 + 1 + 40 * 5];
  if (on) {
    scanning = false;
    const uint8_t r[4] = {7, 1, 0, 0};
    sendFrame(CH_APP, r, 4);
    note("查总线没做完：舵机用力了");
    return;
  }
  for (uint8_t k = 0; k < SCAN_PER_TICK && scanAt < 254; k++, scanAt++)
    if (scsPing(scanAt) && scanCount < 40) scanFound[scanCount++] = scanAt;
  if (scanAt < 254) return;
  scanning = false;
  b[0] = 7;
  b[1] = 1;
  b[2] = 1;
  b[3] = scanCount;
  for (uint8_t i = 0; i < scanCount; i++) {
    uint8_t* o = b + 4 + i * 5;
    uint8_t model[2] = {}, vt[2] = {};
    o[0] = scanFound[i];
    scsRead(scanFound[i], ADDR_MODEL, model, 2);
    scsRead(scanFound[i], ADDR_VOLT, vt, 2);
    o[1] = model[0];
    o[2] = model[1];
    o[3] = vt[0];
    o[4] = vt[1];
  }
  sendFrame(CH_APP, b, 4 + scanCount * 5);
  note("查总线：%d 个舵机回了话", scanCount);
}

// 一件舵机工具的事。查总线分几个周期做，别的一次做完。除了这次开机的增益，都要舵机放松着。
static void runTool(const uint8_t* t, bool on) {
  uint8_t r[8] = {7, t[0], 0};
  switch (t[0]) {
    case 1:
      scanAt = 0;
      scanCount = 0;
      scanning = true;
      scanStep(on);
      return;
    case 2: {
      uint8_t from = t[1], to = t[2];
      bool ok = false;
      if (!on && to < 254 && !scsPing(to)) {
        const uint8_t v = to;
        eepromWrite(from, ADDR_ID, &v, 1, to);
        k_msleep(50);
        ok = scsPing(to) && !scsPing(from);
      }
      r[2] = ok;
      r[3] = from;
      r[4] = to;
      sendFrame(CH_APP, r, 5);
      note(ok ? "%d 号舵机改成了 %d 号" : "%d 号没改成 %d 号", from, to);
      return;
    }
    case 3: {
      uint8_t j = t[1], save = t[4];
      uint8_t back[2] = {};
      bool ok = j < N && !(save && on);
      if (ok) {
        kp[j] = t[2];
        kd[j] = t[3];
        // 先写 EEPROM、等它写完（eepromWrite 最后等 10 毫秒），再写正在用的：XGO 11-05 改成这个顺序。
        if (save) eepromWrite(IDS[j], ADDR_KP, t + 2, 2, IDS[j]);
        writeGains(j);
        ok = scsRead(IDS[j], ADDR_TEMP_KP, back, 2) && back[0] == t[2] && back[1] == t[3];
        uint8_t stored[2] = {};
        if (ok && save) ok = scsRead(IDS[j], ADDR_KP, stored, 2) && stored[0] == t[2] && stored[1] == t[3];
      }
      r[2] = ok;
      r[3] = j;
      r[4] = back[0];
      r[5] = back[1];
      r[6] = save;
      sendFrame(CH_APP, r, 7);
      return;
    }
    case 4: {
      uint16_t ma = t[2] | (t[3] << 8), missing = 0;
      uint8_t unload = t[1] ? UNLOAD_ALL : UNLOAD_HEAT;
      uint16_t units = (uint16_t)lroundf(ma / 6.5f);
      const uint8_t cur[2] = {(uint8_t)(units & 0xFF), (uint8_t)(units >> 8)};
      for (int j = 0; j < N; j++) {
        uint8_t back = 0;
        if (on) {
          missing |= 1u << j;
          continue;
        }
        eepromWrite(IDS[j], ADDR_UNLOAD, &unload, 1, IDS[j]);
        if (ma) eepromWrite(IDS[j], ADDR_PROTECT_MA, cur, 2, IDS[j]);
        if (!scsRead(IDS[j], ADDR_UNLOAD, &back, 1) || back != unload) missing |= 1u << j;
      }
      r[2] = missing == 0;
      r[3] = t[1];
      r[4] = missing & 0xFF;
      r[5] = missing >> 8;
      sendFrame(CH_APP, r, 6);
      note(missing ? "舵机保护有 %d 个没写成" : "舵机保护写好了", __builtin_popcount(missing));
      return;
    }
  }
}

static void controlTask(void*, void*, void*) {
  SERVO.begin(SERVO_BAUD);
  enableFifo(reinterpret_cast<USART_TypeDef*>(DT_REG_ADDR(DT_PHANDLE_BY_IDX(DT_PATH(zephyr_user), serials, 0))));
  for (int i = 0; i < 3; i++) {
    setTorque(false);
    k_msleep(5);
  }
  kp[MOUTH] = MOUTH_KP;
  kd[MOUTH] = MOUTH_KD;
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
    if (want && !on) setGains();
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
    // 舵机工具：上一件做完才取下一件。
    if (scanning) {
      scanStep(on);
    } else {
      uint8_t t[6];
      k_mutex_lock(&toolMu, K_FOREVER);
      memcpy(t, toolAsked, sizeof t);
      toolAsked[0] = 0;
      k_mutex_unlock(&toolMu);
      if (t[0]) runTool(t, on);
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
          } else if (buf[2] == CH_APP && len == 4 && buf[5] == 9 && buf[6] == 1) {   // 只有后面的收串扰补偿
            xtalkAsked = buf[7] | (buf[8] << 8);
          } else if (buf[2] == CH_APP && len >= 2 && len <= 7 && buf[5] == 6) {
            k_mutex_lock(&toolMu, K_FOREVER);
            memset(toolAsked, 0, sizeof toolAsked);
            memcpy(toolAsked, buf + 6, len - 1);
            k_mutex_unlock(&toolMu);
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

// ---- 测距：前面 VL53L1X（TOF400C，Wire1，loop() 里），后面 VL6180X（TOF050C，Wire，IMU 的线程里）----
// 前面的装在躯干前面朝前下方斜 30°，看前面约 20 厘米的地和前面的东西；后面的装在躯干后面朝后下方斜 60°，看退的那边有没有地。
// 两个的地址都是 0x29，各在一条线上（image/machine/vibeduck/README.md「测距」）。都可选：没找到隔两秒再找。
// 测完一次发一帧给 app：类型 8、哪个 u8（0 前、1 后）、距离 u16（毫米）、状态 u8、回光 u16（9.7 定点 MCPS）。
// 状态两种芯片统一成：0 量到了，1 没量到东西（太远、没回光），2 太近，3 芯片出错。

static const uint8_t TOF_ADDR = 0x29;
static const uint32_t TOF_RETRY_MS = 2000;   // 没找到就隔这么久再找：板子上电时它可能还没好
enum { TOF_FRONT = 0, TOF_BACK = 1 };
enum { SEEN = 0, NOTHING = 1, TOO_NEAR = 2, BROKEN = 3 };

static void sendRange(uint8_t which, uint16_t mm, uint8_t status, uint16_t rate) {
  const uint8_t b[7] = {8, which, (uint8_t)(mm & 0xFF), (uint8_t)(mm >> 8), status, (uint8_t)(rate & 0xFF), (uint8_t)(rate >> 8)};
  sendFrame(CH_APP, b, sizeof b);
}

// 后面：VL6180X。照 ST 的 AN4545 和手册：寄存器地址 16 位，多字节的数大端。连续测，一次 50 毫秒。

static bool tofWrite(uint16_t reg, const uint8_t* v, uint8_t n) {
  Wire.beginTransmission(TOF_ADDR);
  Wire.write(reg >> 8);
  Wire.write(reg & 0xFF);
  Wire.write(v, n);
  return Wire.endTransmission() == 0;
}

static bool tofSet(uint16_t reg, uint8_t v) { return tofWrite(reg, &v, 1); }

static bool tofRead(uint16_t reg, uint8_t* out, uint8_t n) {
  Wire.beginTransmission(TOF_ADDR);
  Wire.write(reg >> 8);
  Wire.write(reg & 0xFF);
  if (Wire.endTransmission(false) != 0) return false;
  if (Wire.requestFrom((int)TOF_ADDR, (int)n) != n) return false;
  for (uint8_t i = 0; i < n; i++) out[i] = Wire.read();
  return true;
}

// 找芯片、写 ST 要求的设置、开始连续测。
static bool backBegin() {
  uint8_t id = 0, fresh = 0;
  if (!tofRead(0x0000, &id, 1) || id != 0xB4) return false;   // IDENTIFICATION__MODEL_ID
  if (!tofRead(0x0016, &fresh, 1)) return false;               // SYSTEM__FRESH_OUT_OF_RESET
  if (fresh) {
    // AN4545 的「必须写的私有设置」。
    static const uint16_t PRIV[][2] = {
        {0x0207, 0x01}, {0x0208, 0x01}, {0x0096, 0x00}, {0x0097, 0xFD}, {0x00E3, 0x00}, {0x00E4, 0x04},
        {0x00E5, 0x02}, {0x00E6, 0x01}, {0x00E7, 0x03}, {0x00F5, 0x02}, {0x00D9, 0x05}, {0x00DB, 0xCE},
        {0x00DC, 0x03}, {0x00DD, 0xF8}, {0x009F, 0x00}, {0x00A3, 0x3C}, {0x00B7, 0x00}, {0x00BB, 0x3C},
        {0x00B2, 0x09}, {0x00CA, 0x09}, {0x0198, 0x01}, {0x01B0, 0x17}, {0x01AD, 0x00}, {0x00FF, 0x05},
        {0x0100, 0x05}, {0x0199, 0x05}, {0x01A6, 0x1B}, {0x01AC, 0x3E}, {0x01A7, 0x1F}, {0x0030, 0x00}};
    for (auto& r : PRIV)
      if (!tofSet(r[0], (uint8_t)r[1])) return false;
    if (!tofSet(0x0016, 0x00)) return false;
  }
  return tofSet(0x0011, 0x10)      // GPIO1：中断输出（没接，也照写）
         && tofSet(0x010A, 0x30)   // 取平均的时间
         && tofSet(0x0031, 0xFF)   // 每 255 次重新校一下温漂
         && tofSet(0x002E, 0x01)   // 现在校一次
         && tofSet(0x001C, 0x1E)   // 最长收敛 30 毫秒
         && tofSet(0x001B, 0x04)   // 连续测的间隔：(4+1)×10 = 50 毫秒
         && tofSet(0x0014, 0x04)   // 测完一次就置位，这边去看
         && tofSet(0x0018, 0x03);  // 开始连续测
}

// app 给的串扰补偿（光学盖片反回来的光，9.7 定点 MCPS）：停下、写、再开始。
static void backXtalk(uint16_t v) {
  const uint8_t b[2] = {(uint8_t)(v >> 8), (uint8_t)(v & 0xFF)};
  bool ok = tofSet(0x0018, 0x01) && tofWrite(0x001E, b, 2) && tofSet(0x0018, 0x03);   // SYSRANGE__CROSSTALK_COMPENSATION_RATE
  note(ok ? "后面的测距：串扰补偿改成 %u（/128 MCPS）" : "后面的测距：串扰补偿没写成（%u）", v);
}

// IMU 的线程每个周期调一次（Wire 归这个线程）。
static void pollBack() {
  static bool have = false;
  static uint32_t triedAt = 0;
  uint32_t now = millis();
  if (!have) {
    if (triedAt && now - triedAt < TOF_RETRY_MS) return;
    bool first = triedAt == 0;
    triedAt = now;
    have = backBegin();
    if (have) note("后面的测距：VL6180X 找到了");
    else if (first) note("后面的测距：没找到 VL6180X（IMU 那条线，0x29）");
    return;
  }
  int32_t x = xtalkAsked;
  if (x >= 0) {
    xtalkAsked = -1;
    backXtalk((uint16_t)x);
  }
  uint8_t st = 0;
  if (!tofRead(0x004F, &st, 1)) {   // RESULT__INTERRUPT_STATUS_GPIO
    have = false;
    note("后面的测距：读不到了，过一会儿再找");
    return;
  }
  if ((st & 0x07) != 0x04) return;   // 这一次还没测完
  uint8_t mm = 255, raw = 0, rate[2] = {0, 0};
  bool ok = tofRead(0x0062, &mm, 1) && tofRead(0x004D, &raw, 1) && tofRead(0x0066, rate, 2);
  tofSet(0x0015, 0x07);   // SYSTEM__INTERRUPT_CLEAR
  if (!ok) return;
  // RESULT__RANGE_STATUS 的高 4 位：0 好；6、7、8、11、13、15 没回光或太远；12、14 太近；别的是芯片出错。
  uint8_t code = raw >> 4, status;
  switch (code) {
    case 0: status = SEEN; break;
    case 6: case 7: case 8: case 11: case 13: case 15: status = NOTHING; break;
    case 12: case 14: status = TOO_NEAR; break;
    default: status = BROKEN;
  }
  sendRange(TOF_BACK, mm, status, (uint16_t)(rate[0] << 8 | rate[1]));
}

// 前面：VL53L1X，用 Pololu 的库（arduino-cli lib install "VL53L1X@1.3.1"）。短距离模式（1.3 米以内），一次 50 毫秒。

static VL53L1X front;

static void pollFront(uint32_t now) {
  static bool have = false;
  static uint32_t triedAt = 0;
  if (!have) {
    if (triedAt && now - triedAt < TOF_RETRY_MS) return;
    bool first = triedAt == 0;
    triedAt = now;
    front.setBus(&Wire1);
    front.setTimeout(100);
    have = front.init() && front.setDistanceMode(VL53L1X::Short) && front.setMeasurementTimingBudget(33000);
    if (have) {
      front.startContinuous(50);
      note("前面的测距：VL53L1X 找到了");
    } else if (first) {
      note("前面的测距：没找到 VL53L1X（Qwiic 口，0x29）");
    }
    return;
  }
  if (!front.dataReady()) {
    if (front.last_status != 0) {
      have = false;
      note("前面的测距：读不到了，过一会儿再找");
    }
    return;
  }
  front.read(false);
  uint8_t status;
  switch (front.ranging_data.range_status) {
    case VL53L1X::RangeValid: case VL53L1X::RangeValidNoWrapCheckFail: status = SEEN; break;
    case VL53L1X::RangeValidMinRangeClipped: case VL53L1X::MinRangeFail: status = TOO_NEAR; break;
    case VL53L1X::HardwareFail: status = BROKEN; break;
    default: status = NOTHING;
  }
  float mcps = front.ranging_data.peak_signal_count_rate_MCPS * 128.0f;
  sendRange(TOF_FRONT, front.ranging_data.range_mm, status, (uint16_t)(mcps > 65535.0f ? 65535.0f : mcps));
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
  k_mutex_init(&toolMu);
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
  pollFront(now);
  static uint32_t paintedAt = 0;
  if (now - paintedAt >= 30) {
    paintedAt = now;
    paint(now);
  }
  k_msleep(5);   // loop() 在主线程，优先级比上面三个线程高：要让出来
}
