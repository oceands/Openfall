"""Zero-SDK PCM speaker playback for Live Mode audio output with barge-in interrupt."""

from __future__ import annotations

import io
import os
import queue
import shutil
import subprocess
import sys
import tempfile
import threading
import wave
from collections.abc import Callable


def wrap_pcm16_wav(pcm_bytes: bytes, sample_rate: int = 24000, channels: int = 1) -> bytes:
    """Wrap raw signed 16-bit little-endian PCM samples into a RIFF/WAV container in memory."""
    buf = io.BytesIO()
    with wave.open(buf, "wb") as wf:
        wf.setnchannels(channels)
        wf.setsampwidth(2)
        wf.setframerate(max(8000, int(sample_rate)))
        wf.writeframes(pcm_bytes)
    return buf.getvalue()


def parse_pcm_sample_rate(mime_type: str | None, default: int = 24000) -> int:
    if not mime_type:
        return default
    for part in mime_type.split(";"):
        part = part.strip().lower()
        if part.startswith("rate="):
            try:
                val = int(part.split("=", 1)[1].strip())
                if 8000 <= val <= 96000:
                    return val
            except ValueError:
                pass
    return default


def _default_platform_play(pcm_bytes: bytes, sample_rate: int) -> None:
    if os.environ.get("OPENFALL_DISABLE_AUDIO_PLAYBACK") == "1" or not pcm_bytes:
        return
    wav_bytes = wrap_pcm16_wav(pcm_bytes, sample_rate=sample_rate)

    if sys.platform.startswith("win"):
        try:
            import winsound

            winsound.PlaySound(wav_bytes, winsound.SND_MEMORY)
        except Exception:
            pass
        return

    player = shutil.which("afplay") or shutil.which("aplay") or shutil.which("paplay")
    if not player:
        return
    tmp_path = None
    try:
        with tempfile.NamedTemporaryFile(suffix=".wav", delete=False) as tf:
            tf.write(wav_bytes)
            tmp_path = tf.name
        subprocess.run([player, tmp_path], check=False, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    except Exception:
        pass
    finally:
        if tmp_path:
            try:
                os.unlink(tmp_path)
            except OSError:
                pass


class PcmAudioPlayer:
    """Asynchronous queued speaker player supporting barge-in interruption."""

    def __init__(self, *, play_sink: Callable[[bytes, int], None] | None = None) -> None:
        self._play_sink = play_sink or _default_platform_play
        self._queue: queue.Queue[tuple[bytes, int] | None] = queue.Queue()
        self._closed = False
        self._gen = 0
        self._lock = threading.Lock()
        self._thread = threading.Thread(target=self._worker, name="openfall-pcm-playback", daemon=True)
        self._thread.start()

    def enqueue(self, pcm_bytes: bytes, sample_rate: int = 24000) -> None:
        if self._closed or not pcm_bytes:
            return
        self._queue.put((pcm_bytes, sample_rate))

    def interrupt(self) -> None:
        """Clear pending queued audio chunks and purge active playback."""
        with self._lock:
            self._gen += 1
        while True:
            try:
                self._queue.get_nowait()
            except queue.Empty:
                break
        if self._play_sink is _default_platform_play and sys.platform.startswith("win"):
            try:
                import winsound

                winsound.PlaySound(None, winsound.SND_PURGE)
            except Exception:
                pass

    def close(self) -> None:
        if self._closed:
            return
        self._closed = True
        self.interrupt()
        self._queue.put(None)
        if self._thread.is_alive():
            self._thread.join(timeout=1.0)

    def _worker(self) -> None:
        while True:
            item = self._queue.get()
            if item is None:
                return
            pcm_bytes, sample_rate = item
            try:
                self._play_sink(pcm_bytes, sample_rate)
            except Exception:
                pass
