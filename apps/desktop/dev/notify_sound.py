#!/usr/bin/env python3
"""Writes assets/sounds/notify.wav, Metro's own notification sound.

Two short soft notes (a rising fourth) with a quick attack and an
exponential decay, synthesized here from sine waves: no samples or
third-party audio. Mono, 16-bit, 22,050 Hz, about 0.3 s. Deterministic:
running it again writes the same bytes.

    python3 apps/desktop/dev/notify_sound.py
"""

import math
import struct
import wave
from pathlib import Path

RATE = 22_050
OUT = Path(__file__).resolve().parent.parent / "assets" / "sounds" / "notify.wav"

# (start s, frequency Hz, length s, gain)
NOTES = [(0.0, 880.0, 0.16, 0.42), (0.085, 1174.66, 0.22, 0.36)]


def sample(t: float) -> float:
    total = 0.0
    for start, freq, length, gain in NOTES:
        u = t - start
        if 0.0 <= u < length:
            attack = min(1.0, u / 0.006)
            decay = math.exp(-u * 18.0)
            tone = math.sin(2 * math.pi * freq * u) + 0.18 * math.sin(4 * math.pi * freq * u)
            total += gain * attack * decay * tone
    return total


def main() -> None:
    length = max(start + dur for start, _, dur, _ in NOTES)
    frames = bytearray()
    for i in range(int(length * RATE)):
        value = max(-1.0, min(1.0, sample(i / RATE)))
        frames += struct.pack("<h", int(round(value * 32767 * 0.8)))
    OUT.parent.mkdir(parents=True, exist_ok=True)
    with wave.open(str(OUT), "wb") as f:
        f.setnchannels(1)
        f.setsampwidth(2)
        f.setframerate(RATE)
        f.writeframes(bytes(frames))


if __name__ == "__main__":
    main()
