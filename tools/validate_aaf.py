"""Generate AAFs with an independent writer and verify a complete CLI round trip."""
import json
import os
from pathlib import Path
import struct
import subprocess
import tempfile
import unittest
from urllib.parse import quote
import wave

import aaf2
from aaf2.ama import get_aifc_fmt, get_wave_fmt

EXE = Path(__file__).resolve().parents[1] / "target/release" / (
    "brotools.exe" if os.name == "nt" else "brotools"
)
NAME = "Voix é.wav"


def source32(container, master, media, linked, channels, riff):
    # pyaaf2's high-level WAV reader only admits 16- and 24-bit samples.
    # Build the 32-bit fixture through the lower-level public object model.
    mob = container.create.SourceMob("Original")
    container.content.mobs.append(mob)
    data, source = mob.create_essence(48000, "sound", offline=linked)
    source.segment.length = 7
    if not riff:
        desc = container.create.PCMDescriptor()
        for field, value in {
            "SampleRate": 48000, "AudioSamplingRate": 48000,
            "Channels": channels, "QuantizationBits": 32,
            "BlockAlign": channels * 4, "AverageBPS": channels * 4 * 48000,
        }.items():
            desc[field].value = value
        desc.length = 7
        mob.descriptor = desc
        if data is not None:
            with wave.open(str(media), "rb") as wav:
                data.open("w").write(wav.readframes(7))
    else:
        desc = container.create.WAVEDescriptor()
        desc["SampleRate"].value = 48000
        desc["Summary"].value = get_wave_fmt(str(media))
        desc.length = 7
        mob.descriptor = desc
        if data is not None:
            data.open("w").write(media.read_bytes())
    slot = master.create_timeline_slot(48000)
    slot.segment = mob.create_source_clip(source.slot_id, media_kind="sound", length=7)
    return slot


def aiff_source(media, channels, compressed):
    def chunk(tag, payload):
        return tag + struct.pack(">I", len(payload)) + payload

    with wave.open(str(media), "rb") as wav:
        samples = wav.readframes(7)
    media.unlink()
    common = struct.pack(">HIH", channels, 7, 16) + bytes.fromhex("400ebb80000000000000")
    if compressed:
        form = b"AIFC" + chunk(b"FVER", bytes.fromhex("a2805140"))
        common += b"sowt" + bytes(2)
    else:
        form = b"AIFF"
        samples = b"".join(struct.pack(">h", n) for n, in struct.iter_unpack("<h", samples))
    form += chunk(b"COMM", common) + chunk(b"SSND", bytes(8) + samples)
    path = media.with_suffix(".aifc" if compressed else ".AIFF")
    path.write_bytes(chunk(b"FORM", form))
    return path


def fixture(root, linked, channels=1, width=2, issue=None, riff=False):
    media = root / NAME
    with wave.open(str(media), "wb") as writer:
        writer.setparams((channels, width, 48000, 0, "NONE", "NONE"))
        writer.writeframes(b"".join(
            ((1 if ch == 0 else -1) * value * (1 << (width * 8 - 5))).to_bytes(
                width, "little", signed=True
            )
            for value in range(1, 8) for ch in range(channels)
        ))
    if width == 4 and riff:
        samples = b"".join(struct.pack("<f", (1 if ch == 0 else -1) * value / 16)
                           for value in range(1, 8) for ch in range(channels))
        fmt = struct.pack("<HHIIHH", 3, channels, 48000, 192000 * channels, channels * 4, 32)
        body = b"WAVEfmt " + struct.pack("<I", len(fmt)) + fmt
        body += b"fact" + struct.pack("<II", 4, 7) + b"data" + struct.pack("<I", len(samples)) + samples
        media.write_bytes(b"RIFF" + struct.pack("<I", len(body)) + body)
    source = root / "Session.AAF"
    with aaf2.open(str(source), "w") as f:
        comp = f.create.CompositionMob("Test")
        if issue in ("orphan", "orphan_subclip"):
            comp.usage = "Usage_LowerLevel" if issue == "orphan" else "Usage_SubClip"
        f.content.mobs.append(comp)
        master = f.create.MasterMob("Voice")
        f.content.mobs.append(master)
        if width == 4:
            slot = source32(f, master, media, linked, channels, riff)
        else:
            slot = master.import_audio_essence(str(media), offline=linked)
        if (issue or "").startswith("terminal_"):
            terminal = slot.segment.mob.slots[0].segment
        if issue == "terminal_identity":
            terminal["ChannelIDs"].value = list(range(1, channels + 1))
        if issue == "terminal_slots":
            terminal["MonoSourceSlotIDs"].value = [9, 7]
        if issue == "terminal_select":
            terminal["ChannelIDs"].value = [2]
        if issue == "terminal_width":
            terminal["ChannelIDs"].value = [1] if channels == 2 else [1, 2]
        if issue == "terminal_reversed":
            terminal["ChannelIDs"].value = [2, 1]
        if issue == "byte_rate":
            slot.segment.mob.descriptor["AverageBPS"].value = 48001
        if issue == "align":
            slot.segment.mob.descriptor["BlockAlign"].value = 8
        slot.segment.start = 1
        slot.segment.length = 6
        if riff and width != 4:
            descriptor = f.create.WAVEDescriptor()
            descriptor["SampleRate"].value = 48000
            descriptor.length = 7
            descriptor["Summary"].value = get_wave_fmt(str(media))
            slot.segment.mob.descriptor = descriptor
            if not linked:
                stream = next(iter(f.content.essencedata)).open("w")
                stream.write(media.read_bytes())
        if issue in ("aiff", "aifc", "summary", "bad_codec"):
            media = aiff_source(media, channels, issue in ("aifc", "bad_codec"))
            descriptor = f.create.AIFCDescriptor()
            descriptor["SampleRate"].value = 48000
            descriptor.length = 7
            summary = get_aifc_fmt(str(media))
            if issue == "summary":
                summary[21] = 2
            if issue == "bad_codec":
                summary[38:42] = b"NONE"
            descriptor["Summary"].value = summary
            slot.segment.mob.descriptor = descriptor
            if not linked:
                next(iter(f.content.essencedata)).open("w").write(media.read_bytes())
        if linked:
            locator = f.create.NetworkLocator()
            locator["URLString"].value = "file:///Volumes/Audio/" + quote(media.name)
            slot.segment.mob.descriptor["Locator"].append(locator)
            backup = f.create.NetworkLocator()
            backup["URLString"].value = "file:///Backup/" + quote(media.name)
            slot.segment.mob.descriptor["Locator"].append(backup)

        if issue in ("chain", "multiple"):
            extra = f.create.CompositionMob("Rushes")
            f.content.mobs.append(extra)
            extra.create_picture_slot(24)
            if issue == "multiple":
                extra.create_sound_slot(48000).segment = master.create_source_clip(slot.slot_id)
        if issue in ("chain", "chain_range", "cycle"):
            child = f.create.MasterMob("Selected")
            f.content.mobs.append(child)
            nested = child.create_timeline_slot(48000)
            trim = 3 if issue == "chain_range" else 1
            nested.segment = master.create_source_clip(slot.slot_id, start=trim, length=5)
            if issue == "cycle":
                nested.segment = child.create_source_clip(nested.slot_id, start=0, length=5)
            master, slot = child, nested

        if issue in ("nested", "nested_sequence", "nested_rate", "sequence_cycle", "bad_nested_length", "disconnected", "nested_cycle", "two_roots"):
            comp.usage = "Usage_TopLevel"
            child = f.create.CompositionMob("Phrase")
            child.usage = "Usage_SubClip"
            f.content.mobs.append(child)
            trimmed = child.create_timeline_slot(48000)
            trimmed.segment = master.create_source_clip(slot.slot_id, start=1, length=5)
            lower = f.create.CompositionMob("Scene")
            lower.usage = "Usage_TopLevel" if issue == "two_roots" else "Usage_LowerLevel"
            f.content.mobs.append(lower)
            layer = lower.create_sound_slot(48000)
            ref = child.create_source_clip(trimmed.slot_id, start=0, length=5)
            if issue == "sequence_cycle":
                layer.segment.components.append(lower.create_source_clip(layer.slot_id, start=0, length=5))
                layer.segment.length = 5
            elif issue in ("nested_sequence", "nested_rate", "bad_nested_length"):
                layer.segment.components.append(child.create_source_clip(trimmed.slot_id, start=0, length=2))
                layer.segment.components.append(f.create.Filler("sound", 1))
                layer.segment.components.append(child.create_source_clip(trimmed.slot_id, start=3, length=2))
                layer.segment.length = 6 if issue == "bad_nested_length" else 5
                if issue == "nested_rate":
                    layer.edit_rate = 96000
                    for idx, sub in enumerate(layer.segment.components):
                        sub.length *= 2
                        if idx != 1:
                            sub.start *= 2
                            sub["ChannelIDs"].value = [2, 1]
                    layer.segment.length = 10
            else:
                layer.segment = ref
            if issue == "nested_cycle":
                layer.segment = lower.create_source_clip(layer.slot_id, start=0, length=5)
            if issue != "disconnected":
                master, slot = lower, layer

        def clip(start, length):
            return master.create_source_clip(slot_id=slot.slot_id, start=start, length=length)

        track = comp.create_sound_slot(48000)
        track.name = "Chœur"
        track["PhysicalTrackNumber"].value = 2
        sequence = track.segment
        sequence.components.append(f.create.Filler("sound", 3))
        event = clip(5 if issue == "range" else 1, 3)
        selections = {
            "channels": [1], "zero": [0], "third": [3], "reversed": [2, 1],
            "duplicate": [1, 1], "inconsistent": [2], "mapped": [2],
        }
        if issue in selections:
            event["ChannelIDs"].value = selections[issue]
        if issue == "mapped":
            slot.segment["ChannelIDs"].value = [1, 2]
        if issue == "inconsistent":
            slot.segment["ChannelIDs"].value = [1]
        multiple = (issue or "").startswith("descriptor_")
        if multiple or issue in ("mono_pair", "unaligned_pair"):
            right = root / "Right.wav"
            with wave.open(str(right), "wb") as writer:
                writer.setparams((1, 2, 48000, 0, "NONE", "NONE"))
                writer.writeframes(struct.pack("<7h", *(-i * 2048 for i in range(1, 8))))
            if multiple:
                mob = slot.segment.mob
                second = mob.create_timeline_slot(48000, slot_id=17)
                second.segment = f.create.SourceClip(media_kind="sound", length=7)
                partner = master.create_timeline_slot(48000)
                partner.segment = mob.create_source_clip(17)
                group = f.create.MultipleDescriptor()
                group["SampleRate"].value = 48000
                group.length = 7
                if issue == "descriptor_parent":
                    loc = f.create.NetworkLocator()
                    loc["URLString"].value = "file:///Volumes/Audio/Right.wav"
                    group["Locator"].append(loc)
                # Deliberately reverse storage order and use sparse slot IDs.
                for number, path in ((17, right), (1, media)):
                    desc = f.create.WAVEDescriptor()
                    desc["SampleRate"].value = 48000
                    desc.length = 6 if issue == "descriptor_short" and number == 17 else 7
                    desc["Summary"].value = get_wave_fmt(str(path))
                    if number == 17:
                        if issue == "descriptor_shared":
                            path = media
                        number = {"descriptor_duplicate": 1, "descriptor_unknown": 9,
                                  "descriptor_missing": None}.get(issue, number)
                    if number is not None:
                        desc["LinkedSlotID"].value = number
                    loc = f.create.NetworkLocator()
                    loc["URLString"].value = "file:///Volumes/Audio/" + quote(path.name)
                    desc["Locator"].append(loc)
                    group["FileDescriptors"].append(desc)
                mob.descriptor = group
            else:
                partner = master.import_audio_essence(str(right), offline=linked)
            partner.segment.start = 0 if issue == "unaligned_pair" else 1
            partner.segment.length = 6
            if linked and not multiple:
                loc = f.create.NetworkLocator()
                loc["URLString"].value = "file:///Volumes/Audio/Right.wav"
                partner.segment.mob.descriptor["Locator"].append(loc)
            event["MonoSourceSlotIDs"].value = [slot.slot_id, partner.slot_id]
        if issue == "separate":
            event["MonoSourceSlotIDs"].value = [1, 2]
        if issue == "fade":
            event["FadeInLength"].value = 2
        sequence.components.append(event)
        last = clip(0, 1)
        if issue == "mapped":
            last["ChannelIDs"].value = [1]
        if issue == "reversed":
            last["ChannelIDs"].value = [2, 1]
        sequence.components.append(last)
        sequence.components.append(f.create.Filler("sound", 2))
        sequence.length = 8 if issue == "duration" else 9
        picture = comp.create_picture_slot(24)
        picture.name = "Video"
        other = comp.create_sound_slot(44100 if issue == "rate" else 48000)
        other.name = "Double"
        if issue == "mixed_media":
            high = root / "High.wav"
            with wave.open(str(high), "wb") as writer:
                writer.setparams((1, 2, 96000, 0, "NONE", "NONE"))
                writer.writeframes(struct.pack("<512h", *([8192] * 512)))
            second = f.create.MasterMob("High rate")
            f.content.mobs.append(second)
            high_slot = second.import_audio_essence(str(high), offline=linked)
            if linked:
                loc = f.create.NetworkLocator()
                loc["URLString"].value = "file:///Audio/High.wav"
                high_slot.segment.mob.descriptor["Locator"].append(loc)
            other.edit_rate = 96000
            other.segment = second.create_source_clip(slot_id=high_slot.slot_id, start=256, length=8)
        elif issue == "collision":
            second = f.create.MasterMob("Ambiguous")
            f.content.mobs.append(second)
            duplicate = second.import_audio_essence(str(media), offline=True)
            loc = f.create.NetworkLocator()
            loc["URLString"].value = "file:///Other/" + quote(media.name)
            duplicate.segment.mob.descriptor["Locator"].append(loc)
            other.segment = second.create_source_clip(slot_id=duplicate.slot_id, start=0, length=4)
        else:
            other.segment = clip(0, 4)

        if issue in ("mixed_edits", "fractional_start", "fractional_tail", "fractional_trim"):
            # Own the same edit in different time bases. The second track and
            # the physical recording stay at 48k while sharing the master.
            slot.edit_rate = 144000
            slot.segment.start *= 3
            slot.segment.length *= 3
            track.edit_rate = 96000
            event.start *= 2
            for part in sequence.components:
                part.length *= 2
            sequence.length *= 2
            if issue == "fractional_start":
                sequence.components[0].length += 1
                sequence.components[-1].length -= 1
            if issue == "fractional_tail":
                sequence.components[-1].length += 1
                sequence.length += 1
            if issue == "fractional_trim":
                slot.segment.start += 1
    return media, source


def shared_fixture(root, width, issue=None, linked=False):
    # File slot 1 is the RIGHT stream. The edit requests it first.
    media, source = fixture(root, linked, 1, 2, "descriptor_pair" if linked else "descriptor_embedded")
    media.unlink()
    (root / "Right.wav").unlink()
    bits = width * 8
    left = [-(i << (bits - 5)) for i in range(1, 8)]
    samples = b"".join(n.to_bytes(width, "little", signed=True)
                       for value in left for n in (value, -value))
    guid = bytes.fromhex("0100000000001000800000aa00389b71")
    if issue == "codec":
        guid = b"\x03" + guid[1:]
    fmt = struct.pack("<HHIIHHHHI", 0xfffe, 2, 48000, 96000 * width, width * 2,
                      bits, 22, bits, 0 if issue == "mask" else 3) + guid
    def chunk(name, body):
        return name + struct.pack("<I", len(body)) + body + bytes(len(body) % 2)

    format_chunk = chunk(b"fmt ", fmt)
    audio = chunk(b"data", samples)
    payload = b"WAVE" + format_chunk + audio
    if issue == "metadata":
        info = chunk(b"LIST", b"INFO" + chunk(b"INAM", b"Take"+bytes(1)))
        payload = (b"WAVE" + chunk(b"JUNK", b"x") + chunk(b"bext", bytes(602)) +
                   format_chunk + chunk(b"fact", struct.pack("<I", 7)) + audio +
                   info + chunk(b"PAD ", b"abc"))
    if issue == "format_late":
        payload = b"WAVE" + audio + format_chunk
    payload += {
        "double_data": audio,
        "double_fmt": format_chunk,
        "double_bext": chunk(b"bext", bytes(602)) * 2,
        "double_fact": chunk(b"fact", struct.pack("<I", 7)) * 2,
        "double_info": chunk(b"LIST", b"INFO" + chunk(b"INAM", b"Take" + bytes(1))) * 2,
        "bad_fact": chunk(b"fact", struct.pack("<I", 8)),
        "short_bext": chunk(b"bext", bytes(601)),
        "no_pad": chunk(b"JUNK", b"abc")[:-1],
        "bad_pad": chunk(b"JUNK", b"abc")[:-1] + b"!",
        "partial_tail": b"JUNK",
        "oversize": b"JUNK" + bytes([255]) * 4,
        "playlist": chunk(b"LIST", b"wavl" + audio),
        "routing": chunk(b"chna", bytes(8)),
    }.get(issue, b"")
    stream = b"RIFF" + struct.pack("<I", len(payload)) + payload
    with aaf2.open(str(source), "rw") as f:
        mob = next(iter(f.content.sourcemobs()))
        mob.slots[0]["PhysicalTrackNumber"].value = 2
        if issue != "missing":
            mob.slots[1]["PhysicalTrackNumber"].value = 2 if issue == "duplicate" else 1
        children = []
        for number in ((17, 1) if width == 3 else (1, 17)):
            desc = f.create.PCMDescriptor()
            desc.length = 7
            block = 3 if issue == "depth" and number == 17 else width
            for name, value in dict(SampleRate=48000, AudioSamplingRate=48000,
                                    Channels=1, QuantizationBits=block * 8, BlockAlign=block,
                                    AverageBPS=48000 * block, LinkedSlotID=number).items():
                desc[name].value = value
            if issue == "locator":
                loc = f.create.NetworkLocator()
                loc["URLString"].value = "file:///Audio/Unknown.wav"
                desc["Locator"].append(loc)
            children.append(desc)
        mob.descriptor["FileDescriptors"].value = children
        data = samples if issue == "raw" else stream[:-1] if issue == "short" else stream
        if linked or issue == "both":
            names = ["Shared pair.wav"]
            if issue == "ambiguous":
                names.append("Other.wav")
            for name in names:
                loc = f.create.NetworkLocator()
                loc["URLString"].value = "file:///Audio/" + quote(name)
                mob.descriptor["Locator"].append(loc)
                if issue != "absent":
                    (root / name).write_bytes(data)
        if not linked:
            next(iter(f.content.essencedata)).open("w").write(data)
    return source


def nested_pair(root, linked, issue):
    kind = "unaligned_pair" if issue == "unequal" else "mono_pair"
    _, source = fixture(root, linked, issue=kind)
    with aaf2.open(str(source), "rw") as f:
        comp = next(iter(f.content.compositionmobs()))
        comp.usage = "Usage_TopLevel"
        master = next(iter(f.content.mastermobs()))
        left, right = master.slots
        if issue == "same":
            right.segment = left.segment.copy()
        if issue == "shared":
            loc = right.segment.mob.descriptor["Locator"].value[0]
            loc["URLString"].value = "file:///Volumes/Audio/" + quote(NAME)
        if issue == "mapped":
            left.segment["ChannelIDs"].value = [1]
        child = f.create.CompositionMob("Location pair")
        f.content.mobs.append(child)
        child.usage = "Usage_LowerLevel"
        layer = child.create_sound_slot(96000)
        if issue.startswith("deeper"):
            lower = f.create.CompositionMob("Channel edits")
            f.content.mobs.append(lower)
            lower.usage = "Usage_LowerLevel"
            for i, slot in enumerate((left, right)):
                part = lower.create_sound_slot(48000)
                part.slot_id = slot.slot_id
                side = left.slot_id if issue == "deeper_alias" else slot.slot_id
                if issue == "deeper_cycle" and i == 0:
                    part.segment = lower.create_source_clip(part.slot_id, start=0, length=5)
                elif issue == "deeper_gap" and i == 1:
                    part.segment.components.append(f.create.Filler("sound", 2))
                    part.segment.components.append(master.create_source_clip(side, start=2, length=3))
                    part.segment.length = 5
                else:
                    part.segment = master.create_source_clip(side, start=0, length=5)
                if issue == "deeper_recursive":
                    part.segment["MonoSourceSlotIDs"].value = [left.slot_id, right.slot_id]
            master = lower

        def pair(start, length):
            clip = master.create_source_clip(left.slot_id, start=start, length=length)
            order = [left.slot_id, right.slot_id]
            if issue == "wide":
                order.append(17)
            clip["MonoSourceSlotIDs"].value = order
            return clip

        if issue == "gap":
            layer.segment.components.append(pair(0, 4))
            layer.segment.components.append(f.create.Filler("sound", 2))
            layer.segment.components.append(pair(6, 4))
            layer.segment.length = 10
        else:
            layer.segment = pair(1 if issue == "fractional" else 0, 10)
        event = child.create_source_clip(layer.slot_id, start=1, length=3)
        if issue == "deeper_reverse":
            event["ChannelIDs"].value = [2, 1]
        if issue in ("reversed", "stereo", "single"):
            event["ChannelIDs"].value = {"reversed": [2, 1], "stereo": [1, 2], "single": [1]}[issue]
        if issue == "group":
            other = child.create_timeline_slot(96000)
            other.segment = pair(0, 10)
            event["MonoSourceSlotIDs"].value = [layer.slot_id, other.slot_id]
        comp.slots[0].segment.components[1] = event
    return source


def wide_fixture(root, linked, width, issue=None):
    source = root / "Group.aaf"
    with aaf2.open(str(source), "w") as f:
        comp = f.create.CompositionMob("Group")
        master = f.create.MasterMob("Originals")
        f.content.mobs.append(comp)
        f.content.mobs.append(master)
        ids = []
        for i in range(width):
            path = root / f"Channel {i}.wav"
            factor = 2 if i == 0 and issue == "mixed" else 1
            channels = 2 if i == 0 and issue == "stereo" else 1
            with wave.open(str(path), "wb") as writer:
                writer.setparams((channels, 2, 48000 * factor, 0, "NONE", "NONE"))
                writer.writeframes(struct.pack("<h", (i + 1) * 2048) * 512 * channels)
            slot = master.import_audio_essence(str(path), offline=linked)
            slot.slot_id = 10 + i * 3
            ids.append(slot.slot_id)
            slot.segment.start = (64 + i) * factor
            slot.segment.length = 16 * factor
            if issue == "file_identity":
                slot.segment.mob.slots[0].segment["ChannelIDs"].value = [1]
            if i == 0 and issue in ("file_ids", "file_slots"):
                terminal = slot.segment.mob.slots[0].segment
                if issue == "file_ids":
                    terminal["ChannelIDs"].value = [2]
                else:
                    terminal["MonoSourceSlotIDs"].value = [1, 2]
            if linked:
                loc = f.create.NetworkLocator()
                name = "Channel 0.wav" if issue == "shared" else path.name
                loc["URLString"].value = "file:///Audio/" + quote(name)
                slot.segment.mob.descriptor["Locator"].append(loc)
        if (issue or "").startswith("inner"):
            comp.usage = "Usage_TopLevel"
            child = f.create.CompositionMob("Field source")
            child.usage = "Usage_LowerLevel"
            f.content.mobs.append(child)
            for i, order in enumerate((ids[::-1], ids, ids) if issue == 'inner_wide' else (ids[::-1], ids)):
                layer = child.create_sound_slot(96000)
                event = master.create_source_clip(order[0], start=2, length=10)
                if issue == "inner_width" and i == 1:
                    order = order[:2]
                event["MonoSourceSlotIDs"].value = order
                if i == 0 and issue == "inner_gaps":
                    seq = layer.segment
                    for slots, cut in ((order, 2), (ids, 8)):
                        seq.components.append(f.create.Filler("sound", 2))
                        item = master.create_source_clip(slots[0], start=cut, length=2)
                        item["MonoSourceSlotIDs"].value = slots
                        seq.components.append(item)
                    seq.components.append(f.create.Filler("sound", 2))
                    seq.length = 10
                elif i == 0 and issue in ("inner_silence", "inner_cut", "inner_change", "inner_alias"):
                    event.length = 6
                    layer.segment.components.append(event)
                    rest = f.create.Filler("sound", 4)
                    if issue != "inner_silence":
                        order = ids[:2] if issue == "inner_change" else ids
                        if issue == "inner_alias":
                            order = [ids[0], ids[1], ids[0]]
                        rest = master.create_source_clip(order[0], start=8, length=4)
                        rest["MonoSourceSlotIDs"].value = order
                    layer.segment.components.append(rest)
                    layer.segment.length = 10
                else:
                    layer.segment = event
            master = child
        elif (issue or "").startswith("nested"):
            comp.usage = "Usage_TopLevel"
            child = f.create.CompositionMob("Field source")
            child.usage = "Usage_LowerLevel"
            f.content.mobs.append(child)
            for i, number in enumerate(ids):
                nested = child.create_sound_slot(96000)
                nested.slot_id = number
                seq = nested.segment
                source_id = ids[0] if issue == "nested_same" else number
                trim = 1 if issue == "nested_fraction" else 2
                split = issue == "nested_fragment" and i == 0
                leaf = master.create_source_clip(source_id, start=trim, length=4 if split else 8)
                if issue == "nested_map":
                    leaf["ChannelIDs"].value = [1]
                if issue == "nested_group":
                    leaf["MonoSourceSlotIDs"].value = ids
                gap = issue == "nested_gap" and i == 0
                if gap:
                    seq.components.append(f.create.Filler("sound", 2))
                seq.components.append(leaf)
                if split:
                    seq.components.append(master.create_source_clip(source_id, start=6, length=4))
                if not gap:
                    seq.components.append(f.create.Filler("sound", 2))
                seq.length = 10
            master = child
        track = comp.create_sound_slot(48000)
        track.name = "Field"
        seq = track.segment
        seq.components.append(f.create.Filler("sound", 1))
        for start, length, order in [(1, 3, ids[::-1]), (0, 2, ids)]:
            if issue == "width" and start == 0:
                order = order[:2]
            if issue == "duplicate":
                order[-1] = order[0]
            if issue == "zero":
                order[-1] = 0
            if (issue or "").startswith("inner"):
                event = master.create_source_clip(1 if start else 2, start=start, length=length)
                if issue == "inner_map":
                    event["ChannelIDs"].value = [1, 2]
                if issue in ("inner_group", "inner_wide"):
                    event["MonoSourceSlotIDs"].value = [1, 2, 3] if issue == "inner_wide" else [1, 2]
            else:
                event = master.create_source_clip(order[0], start=start, length=length)
                if issue == "conflict":
                    event["ChannelIDs"].value = [1]
                event["MonoSourceSlotIDs"].value = order
            seq.components.append(event)
        seq.components.append(f.create.Filler("sound", 2))
        seq.length = 8
    return source


def convert(*args):
    return subprocess.run([EXE.parent / "examples" / ("convert" + EXE.suffix), *args], capture_output=True, text=True, timeout=30)


def run(*args):
    return subprocess.run([EXE, *args], capture_output=True, text=True, timeout=30)


class RoundTrip(unittest.TestCase):
    def test_exact_rates(self):
        for linked in (False, True):
            with self.subTest(linked=linked), tempfile.TemporaryDirectory() as directory:
                root = Path(directory)
                _, source = fixture(root, linked, issue="mixed_media")
                dest = root / "new"
                refused = convert(source, dest)
                self.assertNotEqual(refused.returncode, 0)
                self.assertIn("MixedRates(48000)", refused.stderr)
                self.assertFalse(dest.exists())
                for hz in ("0", "44100"):
                    self.assertNotEqual(convert("--aaf-rate", hz, source, dest).returncode, 0)
                    self.assertFalse(dest.exists())
                result = convert("--aaf-rate", "48000", source, dest)
                self.assertEqual(result.returncode, 0, result.stderr)
                report = json.loads((dest / "Import.json").read_bytes())
                self.assertEqual(len(report["assets"]), 3)
                self.assertEqual((dest / report["assets"][1]["path"]).read_bytes(),
                                 (root / "High.wav").read_bytes())
                self.assertIn("96000 Hz to 48000 Hz", str(report["warnings"]))
                clip, = report["timeline"]["tracks"][1]["clips"]
                self.assertEqual((clip["offset"], clip["frames"]), (128, 4))
                self.assertEqual(clip["media"], report["assets"][2]["path"])
                out = root / "mix.wav"
                result = run("render", dest / "Session.brotools", out)
                self.assertEqual(result.returncode, 0, result.stderr)
                data = out.read_bytes()
                for sample in struct.unpack_from("<6f", data, data.index(b"data") + 8):
                    self.assertAlmostEqual(sample, 0.25, places=5)

    def test_nested_pairs(self):
        direct = [(8, 2), (4, -4), (5, -5)]
        edits = {"direct": direct, "stereo": direct, "deeper": direct,
                 "deeper_reverse": [(2, 8), (-4, 4), (-5, 5)],
                 "reversed": [(2, 8), (-4, 4), (-5, 5)],
                 "gap": [(8, 2), (0, 0), (5, -5)], "unequal": [(8, 3), (4, -3), (5, -4)]}
        for linked in (False, True):
            for issue, middle in edits.items():
                with self.subTest(issue=issue, linked=linked), tempfile.TemporaryDirectory() as directory:
                    root = Path(directory)
                    source = nested_pair(root, linked, issue)
                    dest = root / "new"
                    original = source.read_bytes()
                    result = convert(source, dest)
                    self.assertEqual(result.returncode, 0, result.stderr)
                    self.assertEqual((dest / "Source.aaf").read_bytes(), original)
                    report = json.loads((dest / "Import.json").read_bytes())
                    self.assertIn("nested composition Location pair", str(report["warnings"]))
                    clips = report["timeline"]["tracks"][0]["clips"]
                    self.assertEqual(len(clips), 3 if issue == "gap" else 2)
                    self.assertTrue(all(c["right"]["sha256"] for c in clips[:-1]))
                    out = root / "render.wav"
                    result = run("render", dest / "Session.brotools", out)
                    self.assertEqual(result.returncode, 0, result.stderr)
                    data = out.read_bytes()
                    samples = list(struct.iter_unpack("<ff", data[data.index(b"data") + 8:]))
                    expected = [(2, 2), (3, 3), (4, 4)] + middle + [(2, 2), (0, 0), (0, 0)]
                    self.assertEqual(samples, [(l / 16, r / 16) for l, r in expected])
        for issue in ("single", "wide", "group", "same", "shared", "mapped", "fractional",
                      "deeper_alias", "deeper_gap", "deeper_recursive", "deeper_cycle"):
            with self.subTest(issue=issue), tempfile.TemporaryDirectory() as directory:
                root = Path(directory)
                source = nested_pair(root, True, issue)
                before = {p.name: p.read_bytes() for p in root.iterdir()}
                result = convert("--split-aaf-mono", source, root / "new")
                self.assertNotEqual(result.returncode, 0)
                self.assertEqual({p.name: p.read_bytes() for p in root.iterdir()}, before)

    def test_wide_mono(self):
        split = "--split-aaf-mono"
        cases = ((3, True, "file_identity"), (8, False, None), (3, False, "nested"), (8, True, "nested"),
                 (3, True, "inner"), (8, False, "inner"))
        for width, linked, issue in cases:
            with self.subTest(width=width, issue=issue), tempfile.TemporaryDirectory() as directory:
                root = Path(directory)
                source = wide_fixture(root, linked, width, issue)
                original = source.read_bytes()
                dest = root / "new"
                for flags in ([], ["--aaf-rate", "48000"]):
                    refused = convert(*flags, source, dest)
                    self.assertIn("SplitAaf", refused.stderr)
                    self.assertFalse(dest.exists())
                result = convert(split, source, dest)
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual(source.read_bytes(), original)
                self.assertEqual((dest / "Source.aaf").read_bytes(), original)
                report = json.loads((dest / "Import.json").read_bytes())
                doc = json.loads((dest / "Session.brotools").read_bytes())
                ids = [10 + i * 3 for i in range(width)]
                edits = report["split_mono_edits"]
                self.assertEqual([e["source_slots"] for e in edits], [ids[::-1], ids])
                self.assertEqual([e["start"] for e in edits], [1, 4])
                self.assertEqual(edits[0]["output_tracks"], list(range(1, width + 1)))
                self.assertEqual(len(doc["tracks"]), width)
                self.assertIn("muted", str(report["warnings"]))
                trim = int(issue in ("nested", "inner"))
                if issue == "inner":
                    with aaf2.open(str(source)) as f:
                        mob = next(iter(f.content.mastermobs()))
                        self.assertTrue(all(bytes(e["source_mob_id_le"]) == mob.mob_id.bytes_le for e in edits))
                if trim:
                    self.assertIn("nested composition Field source", str(report["warnings"]))
                for i, track in enumerate(doc["tracks"]):
                    self.assertEqual(track["name"], f"Field · ch {i + 1}")
                    self.assertTrue(track["mute"])
                    self.assertEqual([(c["start"], c["offset"], c["frames"]) for c in track["clips"]],
                                     [(1, 64 + width - i + trim, 3), (4, 64 + i + trim, 2)])
                for solo in (None, 0, width - 1):
                    for i, track in enumerate(doc["tracks"]):
                        track["mute"] = i != solo
                    project = dest / f"listen-{solo}.brotools"
                    project.write_text(json.dumps(doc))
                    out = root / f"listen-{solo}.wav"
                    result = run("render", project, out)
                    self.assertEqual(result.returncode, 0, result.stderr)
                    data = out.read_bytes()
                    samples = list(struct.iter_unpack("<ff", data[data.index(b"data") + 8:]))
                    expected = [0] * 8 if solo is None else (
                        [0] + [width - solo] * 3 + [1 + solo] * 2 + [0, 0])
                    self.assertEqual(samples, [(v / 16, v / 16) for v in expected])
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            source = wide_fixture(root, True, 3, "mixed")
            dest = root / "new"
            self.assertIn("MixedRates", convert(split, source, dest).stderr)
            self.assertFalse(dest.exists())
            result = convert(split, "--aaf-rate", "48000", source, dest)
            self.assertEqual(result.returncode, 0, result.stderr)
        # One top-level interval crosses a change of slot order at 96 kHz.
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            source = wide_fixture(root, True, 3, "inner_cut")
            dest = root / "new"
            self.assertIn("SplitAaf", convert(source, dest).stderr)
            self.assertFalse(dest.exists())
            result = convert(split, source, dest)
            self.assertEqual(result.returncode, 0, result.stderr)
            report = json.loads((dest / "Import.json").read_bytes())
            edits = report["split_mono_edits"]
            self.assertEqual([(e["start"], e["source_slots"]) for e in edits],
                             [(1, [16, 13, 10]), (3, [10, 13, 16]), (4, [10, 13, 16])])
            for i, track in enumerate(report["timeline"]["tracks"]):
                self.assertTrue(track["mute"])
                self.assertEqual([(c["start"], c["offset"], c["frames"]) for c in track["clips"]],
                                 [(1, 68 - i, 2), (3, 68 + i, 1), (4, 65 + i, 2)])
        # Entire groups can fall silent at once, including the end of the requested span.
        for issue in ("inner_silence", "inner_gaps"):
            with self.subTest(issue=issue), tempfile.TemporaryDirectory() as directory:
                root = Path(directory)
                source = wide_fixture(root, False, 3, issue)
                dest = root / "new"
                result = convert(split, source, dest)
                self.assertEqual(result.returncode, 0, result.stderr)
                report = json.loads((dest / "Import.json").read_bytes())
                short = issue == "inner_silence"
                self.assertEqual([e["start"] for e in report["split_mono_edits"]],
                                 [1, 4] if short else [1, 3, 4])
                doc = json.loads((dest / "Session.brotools").read_bytes())
                doc["tracks"][0]["mute"] = False
                project = dest / "solo.brotools"
                project.write_text(json.dumps(doc))
                out = root / "solo.wav"
                result = run("render", project, out)
                self.assertEqual(result.returncode, 0, result.stderr)
                data = out.read_bytes()
                samples = list(struct.iter_unpack("<ff", data[data.index(b"data") + 8:]))
                expected = [0, 3, 3, 0, 1, 1, 0, 0] if short else [0, 3, 0, 1, 1, 1, 0, 0]
                self.assertEqual(samples, [(v / 16, v / 16) for v in expected])
        # The same structure with two slots stays one stereo track without split consent.
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            source = wide_fixture(root, False, 2, "inner")
            dest = root / "new"
            result = convert(source, dest)
            self.assertEqual(result.returncode, 0, result.stderr)
            report = json.loads((dest / "Import.json").read_bytes())
            self.assertEqual(report["split_mono_edits"], [])
            tracks = report["timeline"]["tracks"]
            self.assertEqual(len(tracks), 1)
            self.assertEqual(len(tracks[0]["clips"]), 2)
            self.assertTrue(all(c["right"]["sha256"] for c in tracks[0]["clips"]))
        for issue in ("duplicate", "zero", "conflict", "width", "shared", "stereo", "nine",
                      "file_ids", "file_slots", "nested_same", "nested_fraction", "nested_fragment",
                      "nested_map", "nested_group", "nested_gap", "inner_map", "inner_group", "inner_width",
                      "inner_change", "inner_alias", "inner_wide"):
            with self.subTest(issue=issue), tempfile.TemporaryDirectory() as directory:
                root = Path(directory)
                source = wide_fixture(root, True, 9 if issue == "nine" else 3, issue)
                before = {p.name: p.read_bytes() for p in root.iterdir()}
                self.assertNotEqual(convert(split, source, root / "new").returncode, 0)
                self.assertEqual({p.name: p.read_bytes() for p in root.iterdir()}, before)

    def test_shared_stereo(self):
        layouts = [(l, w, None) for l in (False, True) for w in (2, 3, 4)]
        layouts.extend((l, 3, "metadata") for l in (False, True))
        for linked, width, issue in layouts:
            with self.subTest(linked=linked, width=width, issue=issue), tempfile.TemporaryDirectory() as directory:
                root = Path(directory)
                source = shared_fixture(root, width, issue, linked)
                stereo = root / "Shared pair.wav"
                if linked:
                    audio = stereo.read_bytes()
                original = source.read_bytes()
                dest = root / "new"
                result = convert(source, dest)
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual(source.read_bytes(), original)
                self.assertEqual((dest / "Source.aaf").read_bytes(), original)
                report = json.loads((dest / "Import.json").read_bytes())
                self.assertIn("Recording metadata remains", str(report["warnings"]))
                self.assertEqual([(a["slot_id"], a["physical_track"]) for a in report["assets"]],
                                 [(1, 2), (17, 1)])
                if linked:
                    saved, = {a["shared_wave"] for a in report["assets"]}
                    self.assertEqual((dest / saved).read_bytes(), audio)
                    self.assertEqual(stereo.read_bytes(), audio)
                    self.assertEqual({a["linked_name"] for a in report["assets"]}, {stereo.name})
                    stereo.unlink()
                for asset, sign in zip(report["assets"], (1, -1)):
                    with wave.open(str(dest / asset["path"]), "rb") as reader:
                        self.assertEqual((reader.getnchannels(), reader.getsampwidth()), (1, width))
                        self.assertEqual(reader.readframes(8), b"".join(
                            (sign * (i << (width * 8 - 5))).to_bytes(width, "little", signed=True)
                            for i in range(1, 8)))
                out = root / "render.wav"
                result = run("render", dest / "Session.brotools", out)
                self.assertEqual(result.returncode, 0, result.stderr)
                data = out.read_bytes()
                samples = list(struct.iter_unpack("<ff", data[data.index(b"data") + 8:]))
                pairs = [(2, 2), (3, 3), (4, 4), (8, 2), (4, -4), (5, -5), (2, 2), (0, 0), (0, 0)]
                self.assertEqual(samples, [(l / 16, r / 16) for l, r in pairs])
        invalid = ("codec", "mask", "raw", "short", "depth", "locator", "missing", "duplicate",
                   "double_fmt", "double_data", "double_bext", "double_fact", "double_info", "bad_fact",
                   "short_bext", "no_pad", "bad_pad", "partial_tail", "oversize", "playlist",
                   "routing", "format_late")
        for linked, issue in ([(False, i) for i in (*invalid, "both")] +
                              [(True, i) for i in (*invalid, "absent", "ambiguous")]):
            with self.subTest(linked=linked, issue=issue), tempfile.TemporaryDirectory() as directory:
                root = Path(directory)
                source = shared_fixture(root, 2, issue, linked)
                before = {p.name: p.read_bytes() for p in root.iterdir()}
                result = convert(source, root / "new")
                self.assertNotEqual(result.returncode, 0)
                expected = "missing or ambiguous" if issue in ("absent", "ambiguous") else "MultipleDescriptor"
                self.assertIn(expected, result.stderr)
                self.assertEqual({p.name: p.read_bytes() for p in root.iterdir()}, before)

    def test_paired_pcm(self):
        # One interleaved stereo file slot, two sparse mono master slots.
        for width, issue in [(n, mode) for n in (2, 3, 4) for mode in ("normal", "reverse")] + [
                (2, mode) for mode in ("missing", "duplicate", "trim", "wrong_slot", "order",
                                       "physical", "sequence", "linked", "mono", "source", "empty")]:
            with self.subTest(width=width, issue=issue), tempfile.TemporaryDirectory() as directory:
                root = Path(directory)
                media, source = fixture(root, issue == "linked", 1 if issue == "mono" else 2, width)
                with aaf2.open(str(source), "rw") as f:
                    master = next(iter(f.content.mastermobs()))
                    left = master.slots[0]
                    file = left.segment.mob
                    right = master.create_timeline_slot(48000, slot_id=17)
                    if issue == "source":
                        other = f.create.MasterMob("Other")
                        f.content.mobs.append(other)
                        file = other.import_audio_essence(str(media)).segment.mob
                    right.segment = file.create_source_clip(file.slots[0].slot_id,
                                                            start=0 if issue == "trim" else 1, length=6)
                    left.segment["ChannelIDs"].value = [1]
                    if issue != "missing":
                        right.segment["ChannelIDs"].value = [1 if issue == "duplicate" else 2]
                    if issue == "physical":
                        right["PhysicalTrackNumber"].value = 1
                    if issue == "sequence":
                        file.descriptor["SequenceOffset"].value = 1
                    comp = next(iter(f.content.compositionmobs()))
                    order = [17, left.slot_id] if issue == "reverse" else [left.slot_id, 17]
                    if issue == "wrong_slot":
                        order[1] = 18
                    if issue == "empty":
                        # The first slot resolves to channel 1 of the stereo
                        # recording; the second resolves to zero recordings.
                        comp.usage = "Usage_TopLevel"
                        lower = f.create.CompositionMob("Sparse")
                        lower.usage = "Usage_LowerLevel"
                        f.content.mobs.append(lower)
                        first = lower.create_timeline_slot(48000, slot_id=left.slot_id)
                        first.segment = master.create_source_clip(left.slot_id, start=0, length=6)
                        gap = lower.create_sound_slot(48000)
                        gap.slot_id = 17
                        gap.segment.components.append(f.create.Filler("sound", 6))
                        gap.segment.length = 6
                    for event in list(comp.slots[0].segment.components)[1:3]:
                        if issue == "empty":
                            event["SourceID"].value = lower.mob_id
                        event["SourceMobSlotID"].value = 17 if issue == "order" else order[0]
                        event["MonoSourceSlotIDs"].value = order
                    # Keep an unselected reference to the original recording.
                    whole = master.create_timeline_slot(48000, slot_id=23)
                    whole.segment = left.segment.mob.create_source_clip(1, start=1, length=6)
                    comp.slots[2].segment["SourceMobSlotID"].value = 23
                before = {p.name: p.read_bytes() for p in root.iterdir()}
                dest = root / "new"
                result = convert(source, dest)
                if issue not in ("normal", "reverse"):
                    self.assertNotEqual(result.returncode, 0)
                    if issue == "empty":
                        self.assertIn("channel selection requires continuous edits", result.stderr)
                    self.assertEqual({p.name: p.read_bytes() for p in root.iterdir()}, before)
                    continue
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual((dest / "Source.aaf").read_bytes(), before[source.name])
                report = json.loads((dest / "Import.json").read_bytes())
                assets = report["assets"]
                self.assertEqual(len(assets), 2 if issue == "reverse" else 1)
                self.assertEqual((dest / assets[0]["path"]).read_bytes(), before[media.name])
                clips = report["timeline"]["tracks"][0]["clips"]
                self.assertEqual([(c["start"], c["offset"], c["frames"]) for c in clips],
                                 [(3, 2, 3), (6, 1, 1)])
                source.unlink()
                media.unlink()
                out = root / "out.wav"
                result = run("render", dest / "Session.brotools", out)
                self.assertEqual(result.returncode, 0, result.stderr)
                data = out.read_bytes()
                samples = list(struct.iter_unpack("<ff", data[data.index(b"data") + 8:]))
                values = [2, 3, 4, 2, -4, -5, -2, 0, 0] if issue == "reverse" else [2, 3, 4, 8, 4, 5, 2, 0, 0]
                self.assertEqual(samples, [(n / 16, -n / 16) for n in values])

    def test_terminal_mappings(self):
        for linked in (False, True):
            for width in (1, 2):
                with self.subTest(linked=linked, width=width), tempfile.TemporaryDirectory() as directory:
                    self.verify(Path(directory), linked, width, 2, form="terminal_identity", riff=True)
                for issue in ("terminal_select", "terminal_slots", "terminal_reversed", "terminal_width"):
                    with self.subTest(linked=linked, width=width, issue=issue), tempfile.TemporaryDirectory() as directory:
                        root = Path(directory)
                        _, source = fixture(root, linked, channels=width, issue=issue)
                        before = {p.name: p.read_bytes() for p in root.iterdir()}
                        result = convert(source, root / "new")
                        self.assertNotEqual(result.returncode, 0)
                        self.assertIn("terminal AAF file channel selection", result.stderr)
                        self.assertEqual({p.name: p.read_bytes() for p in root.iterdir()}, before)

    def test_exact_audio(self):
        with tempfile.TemporaryDirectory() as directory:
            self.verify(Path(directory), True, 1, 2, form="descriptor_pair")
        for linked in (False, True):
            with self.subTest(linked=linked, pair=True), tempfile.TemporaryDirectory() as directory:
                self.verify(Path(directory), linked, 1, 2, form="mono_pair")
            with self.subTest(linked=linked, aligned=False), tempfile.TemporaryDirectory() as directory:
                self.verify(Path(directory), linked, 1, 2, form="unaligned_pair")
            with self.subTest(linked=linked, riff=True), tempfile.TemporaryDirectory() as directory:
                self.verify(Path(directory), linked, 2, 2, riff=True)
            with self.subTest(linked=linked, mapped=True), tempfile.TemporaryDirectory() as directory:
                self.verify(Path(directory), linked, 2, 2, mapped=True)
            with self.subTest(linked=linked, mixed=True), tempfile.TemporaryDirectory() as directory:
                self.verify(Path(directory), linked, 2, 2, mixed=True)
            with self.subTest(linked=linked, nested=True), tempfile.TemporaryDirectory() as directory:
                self.verify(Path(directory), linked, 2, 2, nested=True)
            for width, floating in ((2, False), (3, False), (4, False), (4, True)):
                with self.subTest(linked=linked, swapped=width, floating=floating), tempfile.TemporaryDirectory() as directory:
                    self.verify(Path(directory), linked, 2, width, riff=floating, form="reversed")
            with self.subTest(linked=linked, sequence=True), tempfile.TemporaryDirectory() as directory:
                self.verify(Path(directory), linked, 2, 2, form="nested_sequence")
            with self.subTest(linked=linked, nested_rate=True), tempfile.TemporaryDirectory() as directory:
                self.verify(Path(directory), linked, 2, 2, form="nested_rate")
            for form in ("aiff", "aifc"):
                with self.subTest(linked=linked, form=form), tempfile.TemporaryDirectory() as directory:
                    self.verify(Path(directory), linked, 2, 2, form=form)
            for channels in (1, 2):
                with self.subTest(linked=linked, channels=channels, floating=True):
                    with tempfile.TemporaryDirectory() as directory:
                        self.verify(Path(directory), linked, channels, 4, riff=True)
                for width in (2, 3, 4):
                    with self.subTest(linked=linked, channels=channels, width=width):
                        with tempfile.TemporaryDirectory() as directory:
                            self.verify(Path(directory), linked, channels, width)

    def verify(self, root, linked, channels, width, riff=False, mapped=False, mixed=False, form=None, nested=False):
        chain = channels == 2 and width == 3 and form is None
        issue = "chain" if chain else "mapped" if mapped else "mixed_edits" if mixed else form
        if nested:
            issue = "nested"
        media, source = fixture(root, linked, channels, width, issue, riff)
        original = source.read_bytes()
        audio = media.read_bytes()
        dest = root / "portable"
        if not linked:
            media.unlink()
        result = convert(source, dest)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(source.read_bytes(), original)
        self.assertEqual((dest / "Source.aaf").read_bytes(), original)
        if linked:
            self.assertEqual(media.read_bytes(), audio)
            media.unlink()
        source.unlink()
        project = dest / "Session.brotools"
        doc = json.loads(project.read_bytes())
        report = json.loads((dest / "Import.json").read_bytes())
        self.assertEqual(report["timeline"], doc)
        self.assertEqual(doc["sample_rate"], 48000)
        self.assertEqual(doc["minimum_frames"], 9)
        self.assertEqual(len(report["assets"]), 4 if form == "unaligned_pair" else 2 if form in ("reversed", "nested_rate", "mono_pair", "descriptor_pair") else 1)
        self.assertIn("Video", str(report["warnings"]))
        if form:
            self.assertEqual((dest / report["assets"][0]["path"]).read_bytes(), audio)
        if chain:
            self.assertEqual(report["composition"], "Test")
            self.assertIn("Omitted non-audio composition Rushes", report["warnings"])
        if nested:
            for name in ("Scene", "Phrase"):
                self.assertIn("nested composition " + name, str(report["warnings"]))
        trimmed = int(chain or nested)
        if channels == 1 or mapped:
            self.assertIn("Chœur (physical track 2)", str(report["warnings"]))
            self.assertIn("split stereo", str(report["warnings"]))
        self.assertEqual([t["name"] for t in doc["tracks"]], ["Chœur", "Double"])
        events = [(3, 2 + trimmed, 3), (6, 1 + trimmed, 1)]
        if form == "unaligned_pair":
            events[0] = (3, 0, 3)
            self.assertIn("trimmed copies", str(report["warnings"]))
            self.assertEqual((dest / report["assets"][1]["path"]).read_bytes(), (root / "Right.wav").read_bytes())
        if form in ("nested_sequence", "nested_rate"):
            events = [(3, 3, 1), (5, 5, 1), (6, 2, 1)]
        self.assertEqual([(c["start"], c["offset"], c["frames"])
                          for c in doc["tracks"][0]["clips"]], events)
        output = root / "render.wav"
        result = run("render", project, output)
        self.assertEqual(result.returncode, 0, result.stderr)
        data = output.read_bytes()
        offset = data.index(b"data") + 8
        samples = list(struct.iter_unpack("<ff", data[offset:]))
        if form == "unaligned_pair":
            pairs = [(2,2),(3,3),(4,4),(8,3),(4,-3),(5,-4),(2,2),(0,0),(0,0)]
            self.assertEqual(samples, [(l / 16, r / 16) for l, r in pairs])
            return
        if form == "descriptor_pair":
            self.assertEqual([a["slot_id"] for a in report["assets"]], [1, 17])
            self.assertEqual(len({tuple(a["mob_id_le"]) for a in report["assets"]}), 1)
        if form in ("mono_pair", "descriptor_pair"):
            clip = doc["tracks"][0]["clips"][0]
            self.assertTrue(clip["right"]["sha256"])
            self.assertEqual((dest / clip["right"]["media"]).read_bytes(), (root / "Right.wav").read_bytes())
            pairs = [(2,2),(3,3),(4,4),(8,2),(4,-4),(5,-5),(2,2),(0,0),(0,0)]
            self.assertEqual(samples, [(l / 16, r / 16) for l, r in pairs])
            return
        if form == "reversed":
            expected = [2, 3, 4, 2, -4, -5, -2, 0, 0]
            self.assertEqual(samples, [(v / 16, -v / 16) for v in expected])
            return
        if mapped:
            # First track selects right then left. The second remains stereo.
            pairs = [(2, -2), (3, -3), (4, -4), (2, -8), (-4, -4), (-5, -5),
                     (2, 2), (0, 0), (0, 0)]
            self.assertEqual(samples, [(lft / 16, rgt / 16) for lft, rgt in pairs])
            return
        expected = [3, 4, 5, 10, 5, 6, 3, 0, 0] if trimmed else [2, 3, 4, 8, 4, 5, 2, 0, 0]
        if form in ("nested_sequence", "nested_rate"):
            expected = [3, 4, 0, 10, 0, 6, 3, 0, 0]
            if form == "nested_rate":
                expected = [-x for x in expected]
        self.assertEqual(samples, [(v / 16, (v if channels == 1 else -v) / 16)
                                   for v in expected])

    def test_invalid_edits_and_media(self):
        invalid_maps = ("zero", "third", "duplicate", "inconsistent", "separate")
        for issue, message in [
            *(("descriptor_" + case, "MultipleDescriptor") for case in
              ("shared", "short", "missing", "duplicate", "unknown", "parent", "embedded")),
            *((issue, "channel selection") for issue in invalid_maps),
            ("summary", "descriptor"), ("bad_codec", "descriptor"),
            ("pcm_disguised", "RIFF/WAVE"), ("wave_disguised", "RIFF/WAVE"),
            ("descriptor_disguised", "RIFF/WAVE"),
            ("align", "descriptor"), ("byte_rate", "descriptor"),
            ("channels", "channel selection"), ("collision", "ambiguous original"),
            ("range", "exceeds source slot"), ("duration", "duration mismatch"),
            ("orphan", "top-level timeline"), ("orphan_subclip", "top-level timeline"),
            ("multiple", "multiple AAF audio compositions"),
            ("disconnected", "disconnected timeline"), ("two_roots", "multiple AAF"),
            ("nested_cycle", "cyclic AAF"), ("sequence_cycle", "cyclic AAF"), ("bad_nested_length", "nested AAF"),
            ("chain_range", "exceeds source slot"), ("cycle", "cyclic AAF source"),
            ("fade", "clip fades"), ("rate", "mixed AAF edit rates"),
            ("fractional_start", "fractional"), ("fractional_trim", "fractional"),
            ("fractional_tail", "fractional"),
            ("missing", "missing or ambiguous"), ("truncated", "descriptor"),
        ]:
            with self.subTest(issue=issue), tempfile.TemporaryDirectory() as directory:
                root = Path(directory)
                channels = 2 if issue in invalid_maps else 1
                media, source = fixture(root, issue != "descriptor_embedded", channels=channels,
                                        issue=issue, riff=issue == "wave_disguised")
                if issue.endswith("_disguised"):
                    # Preserve all declared sample properties while changing the container.
                    aiff_source(media, channels, issue == "pcm_disguised").rename(media)
                if issue == "missing":
                    media.unlink()
                if issue == "truncated":
                    with wave.open(str(media), "wb") as w:
                        w.setparams((1, 2, 48000, 0, "NONE", "NONE"))
                        w.writeframes(bytes(8))
                before = {p.name: p.read_bytes() for p in root.iterdir()}
                result = convert(source, root / "new")
                self.assertNotEqual(result.returncode, 0)
                self.assertIn(message, result.stderr)
                self.assertEqual({p.name: p.read_bytes() for p in root.iterdir()}, before)

    def test_embedded_pcm32_invalid_descriptors(self):
        for issue in ("align", "byte_rate"):
            with self.subTest(issue=issue), tempfile.TemporaryDirectory() as directory:
                root = Path(directory)
                media, source = fixture(root, False, channels=1, width=4, issue=issue)
                media.unlink()
                before = source.read_bytes()
                result = convert(source, root / "new")
                self.assertNotEqual(result.returncode, 0)
                self.assertIn("descriptor", result.stderr)
                self.assertEqual(source.read_bytes(), before)
                self.assertEqual(list(root.iterdir()), [source])

    def test_existing_destination(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            _, source = fixture(root, False)
            dest = root / "existing"
            dest.mkdir()
            file = dest / "Session.brotools"
            file.write_bytes(b"untouched")
            self.assertNotEqual(convert(source, dest).returncode, 0)
            self.assertEqual(file.read_bytes(), b"untouched")


if __name__ == "__main__":
    unittest.main()
