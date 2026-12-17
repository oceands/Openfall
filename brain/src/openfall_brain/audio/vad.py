"""Energy + spectral-flux Voice Activity Detector (16 kHz PCM16LE 20 ms frames)."""

from __future__ import annotations

from dataclasses import dataclass

import numpy as np

SAMPLE_RATE_HZ = 16_000
FRAME_MS = 20
SAMPLES_PER_FRAME = (SAMPLE_RATE_HZ * FRAME_MS) // 1000  # 320 samples
BYTES_PER_FRAME = SAMPLES_PER_FRAME * 2  # 640 bytes (PCM16LE)


@dataclass(frozen=True)
class VadConfig:
    sample_rate: int = SAMPLE_RATE_HZ
    energy_threshold: float = 0.015
    flux_threshold: float = 0.08
    start_trigger_frames: int = 2
    end_trigger_frames: int = 8


@dataclass(frozen=True)
class VadEvent:
    rms: float
    spectral_flux: float
    is_speech: bool
    transition: str | None = None  # "speech_start" | "speech_end" | None


class EnergyFluxVad:
    """Stateful VAD combining normalized RMS energy and spectral flux with hysteresis."""

    def __init__(self, config: VadConfig | None = None) -> None:
        self.config = config or VadConfig()
        self._prev_mag: np.ndarray | None = None
        self._in_speech = False
        self._speech_streak = 0
        self._silence_streak = 0

    @property
    def is_speech(self) -> bool:
        return self._in_speech

    def reset(self) -> None:
        self._prev_mag = None
        self._in_speech = False
        self._speech_streak = 0
        self._silence_streak = 0

    def process_frame(self, pcm16_bytes: bytes) -> VadEvent:
        """Analyze one PCM16LE mono frame and return energy, flux, and hysteresis state."""
        if not pcm16_bytes:
            return VadEvent(rms=0.0, spectral_flux=0.0, is_speech=self._in_speech)

        samples = np.frombuffer(pcm16_bytes, dtype="<i2").astype(np.float32) / 32768.0
        if samples.size == 0:
            return VadEvent(rms=0.0, spectral_flux=0.0, is_speech=self._in_speech)

        rms = float(np.sqrt(np.mean(samples * samples)))
        window = np.hanning(samples.size).astype(np.float32)
        spectrum = np.abs(np.fft.rfft(samples * window))
        norm = float(np.linalg.norm(spectrum))
        if norm > 1e-8:
            spectrum = spectrum / norm

        if self._prev_mag is None or self._prev_mag.shape != spectrum.shape:
            flux = 0.0
        else:
            diff = np.maximum(0.0, spectrum - self._prev_mag)
            flux = float(np.sum(diff))
        self._prev_mag = spectrum

        frame_active = (rms >= self.config.energy_threshold) or (
            rms >= self.config.energy_threshold * 0.6 and flux >= self.config.flux_threshold
        )

        transition: str | None = None
        if not self._in_speech:
            if frame_active:
                self._speech_streak += 1
                if self._speech_streak >= self.config.start_trigger_frames:
                    self._in_speech = True
                    self._silence_streak = 0
                    transition = "speech_start"
            else:
                self._speech_streak = 0
        else:
            if not frame_active:
                self._silence_streak += 1
                if self._silence_streak >= self.config.end_trigger_frames:
                    self._in_speech = False
                    self._speech_streak = 0
                    transition = "speech_end"
            else:
                self._silence_streak = 0

        return VadEvent(
            rms=round(rms, 6),
            spectral_flux=round(flux, 6),
            is_speech=self._in_speech,
            transition=transition,
        )
