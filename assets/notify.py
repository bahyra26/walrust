"""Makes notify.wav, Walrust's own sound for a new message: two soft, rising notes."""

import math
import struct
import wave
from pathlib import Path

RATE = 44_100
LENGTH = 0.55
# (when it starts, pitch in Hz, how loud)
NOTES = [(0.0, 783.99, 0.30), (0.11, 1174.66, 0.34)]


def note(t, pitch):
    """A struck bar: the higher part of the tone dies away sooner."""
    if t < 0:
        return 0.0
    attack = min(1.0, t / 0.006)
    body = math.sin(2 * math.pi * pitch * t) * math.exp(-t * 9)
    shine = math.sin(2 * math.pi * pitch * 3.93 * t) * math.exp(-t * 32) * 0.22
    return attack * (body + shine)


def main():
    count = int(RATE * LENGTH)
    samples = []
    for i in range(count):
        t = i / RATE
        value = sum(loud * note(t - start, pitch) for start, pitch, loud in NOTES)
        # No click where it ends.
        value *= min(1.0, (count - i) / (RATE * 0.05))
        samples.append(round(max(-1.0, min(1.0, value)) * 32767))
    with wave.open(str(Path(__file__).with_name("notify.wav")), "wb") as out:
        out.setnchannels(1)
        out.setsampwidth(2)
        out.setframerate(RATE)
        out.writeframes(struct.pack(f"<{count}h", *samples))


if __name__ == "__main__":
    main()
