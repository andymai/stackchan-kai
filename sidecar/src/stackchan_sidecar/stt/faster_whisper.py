import asyncio
import re
from pathlib import Path

import numpy as np
from faster_whisper import WhisperModel

DEFAULT_MODEL = "base.en"

# These models have the vocabulary of a multilingual model, so the library
# reports that they know each language. Their training was only in English.
_ENGLISH_DISTIL_MODEL = re.compile(
    r"(systran/faster-|distil-whisper/)?distil-(whisper-)?large-v[\d.]+(-ct2)?", re.IGNORECASE
)


def _is_english_model(model_name: str) -> bool:
    # A folder has a name that a person selected, so the name proves nothing.
    if Path(model_name).is_dir():
        return False
    return model_name.endswith(".en") or _ENGLISH_DISTIL_MODEL.fullmatch(model_name) is not None


class FasterWhisperSTT:
    def __init__(
        self, model_name: str = DEFAULT_MODEL, device: str = "cpu", language: str = "en"
    ) -> None:
        # An English-only model does not raise an error for a different
        # language. It writes a warning and listens for English.
        # The multilingual models before large-v3 do not know Cantonese.
        example = "large-v3" if language == "yue" else "base"
        wrong_model = RuntimeError(
            f"The speech model {model_name} does not know stt_language={language}. "
            f"Set stt_model to a model that knows it, for example {example}."
        )
        # The name gives the answer before the download of the model.
        if language != "en" and _is_english_model(model_name):
            raise wrong_model
        self._model = WhisperModel(model_name, device=device, compute_type="int8")
        # The library gives the same list for each multilingual model, also when
        # the model has no token for the language.
        has_token = self._model.hf_tokenizer.token_to_id(f"<|{language}|>") is not None
        if language not in self._model.supported_languages or not has_token:
            raise wrong_model
        self._language = language

    async def transcribe(self, pcm: bytes, sample_rate: int = 16000) -> str:
        return await asyncio.to_thread(self._transcribe_sync, pcm, sample_rate)

    def _transcribe_sync(self, pcm: bytes, sample_rate: int) -> str:
        if not pcm:
            return ""
        samples = np.frombuffer(pcm, dtype=np.int16).astype(np.float32) / 32768.0
        segments, _info = self._model.transcribe(
            samples,
            language=self._language,
            beam_size=1,
            vad_filter=True,
        )
        return " ".join(seg.text.strip() for seg in segments).strip()
