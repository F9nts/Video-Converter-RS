#!/usr/bin/env python3
"""Transcribe a video to a sidecar .srt using faster-whisper.

Run with the isolated whisper venv, e.g.:
    ~/whisper-env/bin/python whisper_srt.py IN.mp4 OUT.srt

Kept separate from the GTK app because that venv has no PyGObject, and the
GUI runs on the system interpreter.
"""

import argparse
import ctypes
import glob
import os
import subprocess
import sys

DEFAULT_MODEL = os.path.expanduser("~/models/faster-whisper-medium")


def preload_cuda_libs():
    """Load the pip-installed CUDA libs before CTranslate2.

    The nvidia-* wheels ship the ICD-style libraries that CTranslate2 dlopens
    at init. Loading them with RTLD_GLOBAL first makes the symbols resolvable.
    """
    try:
        import nvidia.cublas.lib as cublas_lib
        import nvidia.cudnn.lib as cudnn_lib
    except ImportError:
        print("warning: nvidia-cublas-cu12 / nvidia-cudnn-cu12 not installed", file=sys.stderr)
        return

    wanted = [
        (cublas_lib, "libcublasLt.so.12"),
        (cublas_lib, "libcublas.so.12"),
        (cudnn_lib, "libcudnn.so.9"),
    ]
    for pkg, name in wanted:
        for base in pkg.__path__:
            matches = glob.glob(os.path.join(base, name))
            if matches:
                ctypes.CDLL(matches[0], mode=ctypes.RTLD_GLOBAL)
                break
        else:
            print(f"warning: could not find {name}", file=sys.stderr)


def pick_device(requested):
    """Resolve the device to use, and a compute type that it supports.

    'auto' uses the GPU when there is one and falls back to the CPU. The
    CPU does not support float16, so it gets float32 there.
    """
    if requested != "auto":
        return requested, None

    try:
        import ctranslate2
        if ctranslate2.get_cuda_device_count() > 0:
            return "cuda", "float16"
    except Exception:
        pass
    return "cpu", "float32"


def pick_compute_type(requested, device):
    """Use the requested compute type if the device supports it."""
    if requested != "auto":
        return requested
    if device == "cuda":
        return "float16"
    return "float32"


def extract_audio(video_path):
    """Decode to 16 kHz mono float32 via an ffmpeg subprocess."""
    import numpy as np

    cmd = [
        "ffmpeg", "-hide_banner", "-nostdin", "-i", video_path,
        "-f", "f32le", "-acodec", "pcm_f32le", "-ac", "1", "-ar", "16000",
        "pipe:1",
    ]
    proc = subprocess.run(cmd, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    if proc.returncode != 0:
        raise RuntimeError(
            "ffmpeg failed to extract audio:\n"
            + proc.stderr.decode("utf-8", "replace")[-2000:]
        )
    return np.frombuffer(proc.stdout, dtype=np.float32)


def format_timestamp(seconds):
    """Seconds -> SRT timestamp HH:MM:SS,mmm"""
    total_ms = int(round(seconds * 1000))
    hours, rem = divmod(total_ms, 3_600_000)
    minutes, rem = divmod(rem, 60_000)
    secs, ms = divmod(rem, 1000)
    return f"{hours:02d}:{minutes:02d}:{secs:02d},{ms:03d}"


def transcribe_to_srt(video_path, srt_path, model_dir, device, compute_type, language):
    from faster_whisper import WhisperModel

    audio = extract_audio(video_path)
    print(f"audio: {len(audio) / 16000:.1f}s of 16kHz mono", file=sys.stderr)

    model = WhisperModel(model_dir, device=device, compute_type=compute_type)

    segments, info = model.transcribe(audio, language=language)
    print(f"language: {info.language} ({info.language_probability:.2f})", file=sys.stderr)

    blocks = []
    for index, seg in enumerate(segments, 1):
        text = seg.text.strip()
        if not text:
            continue
        line = f"{index}\n{format_timestamp(seg.start)} --> {format_timestamp(seg.end)}\n{text}\n"
        blocks.append(line)
        print(f"[{seg.start:7.2f}s -> {seg.end:7.2f}s] {text}", file=sys.stderr)

    with open(srt_path, "w", encoding="utf-8") as f:
        f.write("\n".join(blocks))

    return len(blocks), info.language


def main():
    ap = argparse.ArgumentParser(description="Transcribe a video to .srt")
    ap.add_argument("input", help="input video path")
    ap.add_argument("output", help="output .srt path")
    ap.add_argument("--model", default=DEFAULT_MODEL)
    ap.add_argument("--device", default="auto",
                    help="cuda, cpu, or auto (auto picks the GPU if there is one)")
    ap.add_argument("--compute-type", default="auto",
                    help="float16, float32, int8, or auto")
    ap.add_argument("--language", default=None, help="force a language code, e.g. en")
    args = ap.parse_args()

    if not os.path.exists(args.input):
        print(f"error: input not found: {args.input}", file=sys.stderr)
        return 1
    if not os.path.isdir(args.model):
        print(f"error: model dir not found: {args.model}", file=sys.stderr)
        return 1

    device, auto_compute = pick_device(args.device)
    compute_type = pick_compute_type(args.compute_type, device)
    if auto_compute:
        print(f"device: {device} ({compute_type})", file=sys.stderr)
    else:
        print(f"device: {device} ({compute_type}, as requested)", file=sys.stderr)

    if device == "cuda":
        preload_cuda_libs()

    try:
        count, lang = transcribe_to_srt(
            args.input, args.output, args.model,
            device, compute_type, args.language,
        )
    except Exception as exc:
        print(f"error: {exc}", file=sys.stderr)
        return 1

    print(f"OK {count} cues, language={lang} -> {args.output}", file=sys.stderr)
    return 0


if __name__ == "__main__":
    sys.exit(main())
