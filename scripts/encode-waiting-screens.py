"""Encode Tarmac fallback pictures with the bridge's CarPlay H.264 settings."""
from pathlib import Path
import subprocess
import sys
import tempfile

from PIL import Image

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "platforms/raspberrypi/dashboard"))
sys.path.insert(0, str(ROOT / "tooling"))
from dashboard import encode
from waiting_iphone_config import Writer, escape


def decoder_config(width, height):
    """Extend the 800×480 iPhone SPS after POC conversion to our HD canvases.

    Some radios keep the first SPS/PPS for the whole session. An all-intra
    x264 SPS uses a 4-bit frame number and no reference frames, so even
    perfectly decodable menu pictures can break the switch to the phone.
    """
    w = Writer()
    w.u(8, 100)  # High profile, no intra-only constraint
    w.u(8, 0)
    w.u(8, 40 if height == 1080 else 31)
    w.ue(0)  # SPS ID
    w.ue(1)  # 4:2:0, 8 bits
    w.ue(0)
    w.ue(0)
    w.u(2, 0)  # No transform bypass or scaling matrices
    w.ue(8)  # 12-bit frame_num
    w.ue(2)  # pic_order_cnt_type after h264_poc.h
    w.ue(4)  # Reference frames
    w.u(1, 0)
    w.ue(width // 16 - 1)
    w.ue((height + 15) // 16 - 1)
    w.u(2, 3)  # Progressive picture, direct 8x8 inference
    padding = -height % 16
    w.u(1, int(bool(padding)))
    if padding:
        for edge in (0, 0, 0, padding // 2):  # Crop 1088 to 1080 in 4:2:0 units
            w.ue(edge)
    w.u(1, 1)  # VUI
    w.u(2, 0)  # No aspect ratio or overscan
    w.u(1, 1)  # Video signal type
    w.u(3, 5)
    w.u(2, 3)  # Full range, colour description present
    for value in (1, 13, 6):  # BT.709 primaries, sRGB transfer, SMPTE 170M matrix
        w.u(8, value)
    w.u(5, 0)  # No chroma location, timing, HRD or picture structure
    w.u(2, 3)  # Bitstream restrictions, motion vectors over picture boundaries
    for value in (2, 1, 16, 16, 0, 4):  # No reordering, four buffered pictures
        w.ue(value)
    w.u(1, 1)
    while len(w.bits) % 8:
        w.u(1, 0)
    return bytes.fromhex("00000001 27") + escape(w.bytes()) + bytes.fromhex("00000001 28ee3cb0")


waiting = ROOT / "assets/waiting"
converter = ROOT / "tooling/waiting_iphone_config.py"
for width, height in [(800, 480), (1280, 720), (1920, 1080)]:
    png = waiting / f"attente-{width}x{height}.png"
    video = png.with_suffix(".h264")
    # Generate from the stream contract, never from the previous output file.
    with Image.open(png) as image, tempfile.TemporaryDirectory(dir=waiting) as tmp:
        if image.size != (width, height):
            raise ValueError(f"Wrong dimensions for {png}")
        output = Path(tmp) / video.name
        reference = Path(tmp) / "parameters.h264"
        reference.write_bytes(decoder_config(width, height))
        encode(image.convert("RGB"), reference, output, converter)
        subprocess.run([
            "ffmpeg", "-v", "error", "-xerror", "-i", output, "-f", "null", "-",
        ], check=True)
        details = subprocess.check_output([
            "ffprobe", "-v", "error", "-count_frames", "-select_streams", "v:0",
            "-show_entries", "stream=width,height,nb_read_frames", "-of", "csv=p=0", output,
        ], text=True)
        if details.strip() != f"{width},{height},2" or output.stat().st_size > 1024 * 1024:
            raise ValueError(f"Invalid video for {png}")
        output.chmod(0o644)
        output.replace(video)
