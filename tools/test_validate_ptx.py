"""Checks the PTX validator's own fade anchoring against hand-worked cases."""
from fractions import Fraction

from validate_ptx import MUSICAL, ORIGIN, Source, nearest


def anchor(tick, bpm=120, rate=48000):
    s = Source.__new__(Source)
    s.rate, s.tempo = rate, [(0, Fraction(bpm))]
    return s.anchor(MUSICAL | (ORIGIN + tick))


# Exactly 1000.5 rounds up, which reaches the second of two adjacent clips.
assert anchor(40020) == 1001
assert nearest([1000, 1001], anchor(40020)) == 1
# Exactly 1501.5 on paper, just below it in double precision.
assert anchor(60060) == 1501
assert nearest([1501, 1502], anchor(60060)) == 0
assert anchor(-5) == 0
print("OK")
