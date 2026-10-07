#!/usr/bin/env python3
"""做一段测试录音给 voice-test.sh 当麦克风：安静 1 秒、响 1.2 秒、安静 1 秒、响 0.8 秒、安静 3 秒。
音频进程的断句只看音量，所以用噪声就够，不用真人声。16 kHz、16 位、单声道。

    image/test-mic.py 输出.wav
"""
import random, struct, sys, wave

RATE = 16000

def quiet(secs):
    return [0] * int(secs * RATE)

def loud(secs):
    r = random.Random(1)
    return [int(r.uniform(-0.3, 0.3) * 32767) for _ in range(int(secs * RATE))]

samples = quiet(1.0) + loud(1.2) + quiet(1.0) + loud(0.8) + quiet(3.0)
with wave.open(sys.argv[1], "wb") as w:
    w.setnchannels(1)
    w.setsampwidth(2)
    w.setframerate(RATE)
    w.writeframes(struct.pack("<%dh" % len(samples), *samples))
