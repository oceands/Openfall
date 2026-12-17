"""Optional OS native spoken replies (TTS, off by default)."""

from __future__ import annotations

import asyncio
import inspect
import os
import sys
from typing import Awaitable, Callable

from openfall_brain.safety.redact import scrub_text

TtsCallback = Callable[[str, bool], None | Awaitable[None]]


class TtsSpeaker:
    """Executes OS-native TTS when enabled; off by default."""

    def __init__(
        self,
        *,
        enabled: bool = False,
        callback: TtsCallback | None = None,
    ) -> None:
        self.enabled = bool(enabled)
        self._callback = callback
        self._active_proc: asyncio.subprocess.Process | None = None

    async def stop(self) -> None:
        proc = self._active_proc
        if proc is not None and proc.returncode is None:
            proc.terminate()
            try:
                await asyncio.wait_for(proc.wait(), timeout=1.0)
            except asyncio.TimeoutError:
                proc.kill()
        self._active_proc = None

    async def speak(self, text: str, *, interrupt: bool = False) -> bool:
        """Speak *text* if enabled. Returns True if spoken, False if disabled/empty."""
        if not self.enabled:
            return False
        clean = scrub_text(text).strip()
        if not clean:
            return False
        if interrupt:
            await self.stop()

        if self._callback is not None:
            res = self._callback(clean, interrupt)
            if inspect.isawaitable(res):
                await res
            return True

        await self._speak_native(clean)
        return True

    async def _speak_native(self, text: str) -> None:
        env = os.environ.copy()
        env["OPENFALL_TTS_TEXT"] = text
        if sys.platform.startswith("win"):
            ps_script = (
                "Add-Type -AssemblyName System.Speech; "
                "$s = New-Object System.Speech.Synthesis.SpeechSynthesizer; "
                "$s.Speak($env:OPENFALL_TTS_TEXT)"
            )
            self._active_proc = await asyncio.create_subprocess_exec(
                "powershell",
                "-NoProfile",
                "-Command",
                ps_script,
                env=env,
                stdout=asyncio.subprocess.DEVNULL,
                stderr=asyncio.subprocess.DEVNULL,
            )
            await self._active_proc.wait()
        elif sys.platform == "darwin":
            self._active_proc = await asyncio.create_subprocess_exec(
                "say",
                text,
                stdout=asyncio.subprocess.DEVNULL,
                stderr=asyncio.subprocess.DEVNULL,
            )
            await self._active_proc.wait()
        self._active_proc = None
