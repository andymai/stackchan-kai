import uvicorn

from .app import create_app
from .config import Settings, load_settings
from .llm import LLMProvider
from .logging import setup_logging
from .session_store import SessionStore
from .stt import STTProvider
from .tts import TTSProvider


def _build_stt(settings: Settings) -> STTProvider:
    if settings.stt_provider == "openai":
        from .stt import openai_whisper

        return openai_whisper.OpenAIWhisperSTT(
            api_key=settings.openai_api_key,
            model=settings.stt_model or openai_whisper.DEFAULT_MODEL,
            language=settings.stt_language,
        )
    if settings.stt_provider == "deepgram":
        from .stt import deepgram

        return deepgram.DeepgramSTT(
            api_key=settings.deepgram_api_key,
            model=settings.stt_model or deepgram.DEFAULT_MODEL,
            language=settings.stt_language,
        )
    from .stt import faster_whisper

    return faster_whisper.FasterWhisperSTT(
        model_name=settings.stt_model or faster_whisper.DEFAULT_MODEL,
        language=settings.stt_language,
    )


def _build_llm(settings: Settings) -> LLMProvider:
    if settings.llm_provider == "openai":
        from .llm import openai

        return openai.OpenAILLM(
            api_key=settings.openai_api_key,
            model=settings.llm_model or openai.DEFAULT_MODEL,
        )
    if settings.llm_provider == "ollama":
        from .llm import ollama

        return ollama.OllamaLLM(
            host=settings.ollama_host,
            model=settings.llm_model or ollama.DEFAULT_MODEL,
        )
    from .llm import anthropic

    return anthropic.AnthropicLLM(
        api_key=settings.anthropic_api_key,
        model=settings.llm_model or anthropic.DEFAULT_MODEL,
    )


def _build_tts(settings: Settings) -> TTSProvider:
    if settings.tts_provider == "piper":
        from .tts import PiperProvider

        # load_settings() already enforces piper_model_path != None
        # when tts_provider=piper, so the assertion is a type narrow,
        # not a runtime guard.
        assert settings.piper_model_path is not None
        return PiperProvider(
            model_path=settings.piper_model_path,
            speaker_id=settings.piper_speaker_id,
        )
    if settings.tts_provider == "elevenlabs":
        from .tts import ElevenLabsProvider

        return ElevenLabsProvider(
            api_key=settings.elevenlabs_api_key,
            voice_id=settings.elevenlabs_voice_id,
            model_id=settings.elevenlabs_model_id,
        )
    from .tts import EspeakProvider

    return EspeakProvider(voice=settings.espeak_voice, wpm=settings.espeak_wpm)


def main() -> None:
    settings = load_settings()
    setup_logging(settings.log_level)

    stt = _build_stt(settings)
    llm = _build_llm(settings)
    tts = _build_tts(settings)
    session_store = SessionStore()
    app = create_app(settings, stt, llm, session_store, tts=tts)

    uvicorn.run(app, host=settings.host, port=settings.port, log_config=None)


if __name__ == "__main__":
    main()
