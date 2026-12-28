"""Validate one known demo member without retaining or playing reference media."""
import os
import struct
import subprocess
import sys
import tempfile
import zlib
from pathlib import Path

SUFFIX = "/Audio Files/Mangled Vox print_01.L.wav"
SIZE = 63791572
CRC = 0x227FB9C9
APP = Path(__file__).resolve().parents[1]/"target"/"release"/("brotools.exe" if os.name == "nt" else "brotools")


def validate(archive, root):
    src = root/"input.wav"
    project = root/"session.json"
    mix = root/"mix.wav"
    # A partial archive can make 7z report failure even for a complete entry.
    # Verify the member separately against the observed local ZIP descriptor.
    listing = subprocess.run(["7z","l","-ba","-slt","--",archive], capture_output=True, text=True, errors="replace")
    paths = [line[7:] for line in listing.stdout.splitlines() if line.startswith("Path = ") and line.endswith(SUFFIX) and not line.startswith("Path = __MACOSX/")]
    if len(paths) != 1:
        raise ValueError("Need one matching mono reference member")
    with subprocess.Popen(["7z","x","-so","-spd","--",archive,paths[0]],
                          stdout=subprocess.PIPE, stderr=subprocess.DEVNULL) as proc:
        data = proc.stdout.read(SIZE+1)
        proc.stdout.close()
    if len(data) != SIZE or zlib.crc32(data) != CRC:
        raise ValueError("incomplete or different reference member")
    src.write_bytes(data)
    del data
    for args in [("import",project,src),("check",project),("render",project,mix)]:
        subprocess.run([APP,*args],check=True)
    with src.open("rb") as original, mix.open("rb") as output:
        frames = find_data(original, 1)//4
        if find_data(output, 2) != frames*8:
            raise ValueError("frame count mismatch")
        count = 0
        while count < frames:
            n = min(frames-count, 32768)
            samples = struct.unpack(f"<{n}f", original.read(n*4))
            stereo = struct.unpack(f"<{2*n}f", output.read(n*8))
            if samples != stereo[::2] or samples != stereo[1::2]:
                raise ValueError(f"null failure in block starting at {count}")
            count += n
        print(f"{count} frames verified, both output channels null exactly")


def find_data(stream, channels):
    if stream.read(12)[8:] != b"WAVE":
        raise ValueError("expected WAV")
    valid = False
    while True:
        tag, size = struct.unpack("<4sI",stream.read(8))
        if tag == b"data" and valid:
            return size
        if tag == b"fmt ":
            fmt = stream.read(size)
            code, ch, rate, _, _, bits = struct.unpack_from("<HHIIHH",fmt)
            if code == 65534:
                code = struct.unpack_from("<H",fmt,24)[0]
            valid = (code,ch,rate,bits) == (3,channels,48000,32)
        else:
            stream.seek(size+size%2,1)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as folder:
        validate(Path(sys.argv[1]),Path(folder))
