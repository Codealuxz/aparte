"""Fabrique reception.wav : deux notes douces et brèves. Usage : python3 reception.py"""
import math
import struct
import wave
from pathlib import Path

CADENCE = 44_100
DUREE = 0.36
CRETE = 0.28
# (départ en secondes, fréquence en hertz, force)
NOTES = [(0.0, 659.26, 0.75), (0.085, 987.77, 1.0)]


def note(t, frequence):
    if t < 0:
        return 0.0
    attaque = min(1.0, t / 0.005)
    corps = math.sin(2 * math.pi * frequence * t) * math.exp(-t * 17)
    eclat = 0.22 * math.sin(2 * math.pi * frequence * 3.0 * t) * math.exp(-t * 60)
    return attaque * (corps + eclat)


total = int(CADENCE * DUREE)
signal = [sum(force * note(i / CADENCE - depart, f) for depart, f, force in NOTES) for i in range(total)]
# Les 40 dernières millisecondes descendent à zéro, sinon la coupure claque.
fin = int(CADENCE * 0.04)
signal = [v * min(1.0, (total - 1 - i) / fin) for i, v in enumerate(signal)]
gain = CRETE / max(map(abs, signal))

with wave.open(str(Path(__file__).with_name("reception.wav")), "wb") as sortie:
    sortie.setnchannels(1)
    sortie.setsampwidth(2)
    sortie.setframerate(CADENCE)
    sortie.writeframes(b"".join(struct.pack("<h", round(v * gain * 32767)) for v in signal))
