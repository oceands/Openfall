"""Phase 1 audio pipeline (VAD, streaming STT, batch/whisper.cpp STT, optional TTS).

NOTE: Must NOT eagerly import ``openfall_brain.audio.local_onnx`` (Phase 2).
"""

from openfall_brain.audio.stt_batch import BatchSttEngine, WhisperCppClient, pcm16_to_wav_bytes
from openfall_brain.audio.stt_streaming import StreamingSttSession, TranscriptChunk
from openfall_brain.audio.tts import TtsSpeaker
from openfall_brain.audio.vad import EnergyFluxVad, VadConfig, VadEvent

__all__ = [
    "BatchSttEngine",
    "EnergyFluxVad",
    "StreamingSttSession",
    "TranscriptChunk",
    "TtsSpeaker",
    "VadConfig",
    "VadEvent",
    "WhisperCppClient",
    "pcm16_to_wav_bytes",
]
