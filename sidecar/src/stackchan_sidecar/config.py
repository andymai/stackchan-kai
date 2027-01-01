from pathlib import Path
from typing import Literal

from pydantic import Field
from pydantic_settings import BaseSettings, SettingsConfigDict

_WHISPER_LANGUAGES = (
    "af am ar as az ba be bg bn bo br bs ca cs cy da de el en es et eu fa fi fo fr gl gu ha haw "
    "he hi hr ht hu hy id is it ja jw ka kk km kn ko la lb ln lo lt lv mg mi mk ml mn mr ms mt my "
    "ne nl nn no oc pa pl ps pt ro ru sa sd si sk sl sn so sq sr su sv sw ta te tg th tk tl tr tt "
    "uk ur uz vi yi yo yue zh"
)
# https://developers.deepgram.com/docs/models-languages-overview
_DEEPGRAM_LANGUAGES = (
    f"{_WHISPER_LANGUAGES} multi ab ady ak brx ckb dav dv fy kab kbd kln kmr kok ks ky lg luo mhr "
    "nr or rw sat taq tn ug ve xh zu af-ZA ar-AE ar-DZ ar-EG ar-IQ ar-IR ar-JO ar-KW ar-LB ar-MA "
    "ar-PS ar-QA ar-SA ar-SD ar-SY ar-TD ar-TN as-IN cs-CZ da-DK de-AT de-CH de-DE en-AU en-CA "
    "en-GB en-IE en-IN en-NZ en-US es-419 es-LATAM fr-CA gu-IN hi-Latn is-IS ka-GE kk-KZ ko-KR "
    "nl-BE pa-IN ps-AF pt-BR pt-PT sv-SE th-TH tr-TR uz-UZ zh-CN zh-HK zh-Hans zh-Hant zh-TW"
)


class Settings(BaseSettings):
    model_config = SettingsConfigDict(
        env_file=".env",
        env_file_encoding="utf-8",
        extra="ignore",
    )

    host: str = "0.0.0.0"
    port: int = 8080
    # Unset means the default model of the selected provider.
    stt_model: str | None = None
    llm_model: str | None = None
    stt_language: str = "en"
    persona: str = "stack-chan"
    personas_dir: Path = Path("./personas")
    log_level: str = "INFO"

    stt_provider: Literal["faster_whisper", "openai", "deepgram"] = "faster_whisper"
    llm_provider: Literal["anthropic", "openai", "ollama"] = "anthropic"
    # `espeak_ng` is the zero-config default — ships in every Linux/
    # macOS distro and produces audible (if synthetic) output without
    # an API key or model file. `piper` and `elevenlabs` are quality
    # opt-ins; see docs/sidecar.md for the setup steps each needs.
    tts_provider: Literal["espeak_ng", "piper", "elevenlabs"] = "espeak_ng"
    ollama_host: str = "http://localhost:11434"

    stt_timeout_seconds: float = Field(default=10.0, gt=0.0)
    llm_timeout_seconds: float = Field(default=20.0, gt=0.0)
    # The firmware stops the request after 15 s (`REQUEST_TIMEOUT_MS`), and its
    # limit includes the upload of the audio.
    total_timeout_seconds: float = Field(default=13.0, gt=0.0)
    stt_max_attempts: int = Field(default=2, ge=1)
    llm_max_attempts: int = Field(default=2, ge=1)
    retry_initial_backoff_seconds: float = Field(default=0.5, ge=0.0)

    # TTS knobs. Audio is cached in memory and the firmware fetches it
    # within seconds; 60 s TTL gives generous headroom for a slow
    # firmware roundtrip without holding bytes forever. Cache capacity
    # bounds the worst-case memory footprint (~256 KB * 32 ~= 8 MB).
    tts_audio_ttl_seconds: float = Field(default=60.0, gt=0.0)
    tts_audio_cache_capacity: int = Field(default=32, ge=1)
    # eSpeak-NG voice + speech rate; both ignored for other providers.
    espeak_voice: str = "en"
    espeak_wpm: int = Field(default=175, ge=80, le=450)
    # Piper voice model. Path to the `.onnx` file; the sibling
    # `.onnx.json` metadata is auto-discovered by piper. `None` means
    # piper isn't configured — selecting `tts_provider=piper` without
    # this set fails fast at startup.
    piper_model_path: Path | None = None
    # Speaker index for multi-speaker piper models; ignored on
    # single-speaker ones.
    piper_speaker_id: int | None = None
    # ElevenLabs voice + model selectors. Voice id defaults to Rachel
    # (a public preset); operators with a cloned voice override it.
    # `eleven_turbo_v2_5` is the latency-optimised model — cheaper and
    # fast enough for a desk toy; switch to `eleven_multilingual_v2`
    # for non-English voices.
    elevenlabs_voice_id: str = "21m00Tcm4TlvDq8ikWAM"
    elevenlabs_model_id: str = "eleven_turbo_v2_5"

    bearer_token: str = Field(default="", alias="SIDECAR_BEARER_TOKEN")
    anthropic_api_key: str = Field(default="", alias="ANTHROPIC_API_KEY")
    openai_api_key: str = Field(default="", alias="OPENAI_API_KEY")
    deepgram_api_key: str = Field(default="", alias="DEEPGRAM_API_KEY")
    elevenlabs_api_key: str = Field(default="", alias="ELEVENLABS_API_KEY")

    firmware_url: str = Field(default="http://stackchan.local", alias="STACKCHAN_FIRMWARE_URL")
    firmware_token: str = Field(default="", alias="STACKCHAN_FIRMWARE_TOKEN")
    companion_enabled: bool = Field(default=True, alias="SIDECAR_COMPANION_ENABLED")


def _check_stt_language(settings: Settings) -> None:
    is_deepgram = settings.stt_provider == "deepgram"
    known = _DEEPGRAM_LANGUAGES if is_deepgram else _WHISPER_LANGUAGES
    if settings.stt_language not in known.split():
        raise RuntimeError(
            f"stt_language={settings.stt_language!r} is not a language code of "
            f"stt_provider={settings.stt_provider}. Set it to a Whisper language code, "
            "for example en, de or ja."
        )


def load_settings() -> Settings:
    settings = Settings()
    if not settings.bearer_token:
        raise RuntimeError(
            "SIDECAR_BEARER_TOKEN is not set. Refusing to start without a bearer "
            "token — set it in .env or the process environment."
        )
    if settings.stt_provider == "openai" and not settings.openai_api_key:
        raise RuntimeError(
            "OPENAI_API_KEY is required when stt_provider=openai. "
            "Set it in .env or the process environment."
        )
    if settings.stt_provider == "deepgram" and not settings.deepgram_api_key:
        raise RuntimeError(
            "DEEPGRAM_API_KEY is required when stt_provider=deepgram. "
            "Set it in .env or the process environment."
        )
    if settings.llm_provider == "anthropic" and not settings.anthropic_api_key:
        raise RuntimeError(
            "ANTHROPIC_API_KEY is required when llm_provider=anthropic. "
            "Set it in .env or the process environment."
        )
    if settings.llm_provider == "openai" and not settings.openai_api_key:
        raise RuntimeError(
            "OPENAI_API_KEY is required when llm_provider=openai. "
            "Set it in .env or the process environment."
        )
    if settings.tts_provider == "piper" and settings.piper_model_path is None:
        raise RuntimeError(
            "piper_model_path is required when tts_provider=piper. "
            "Point it at a downloaded .onnx voice model (see docs/voice.md)."
        )
    if settings.tts_provider == "elevenlabs" and not settings.elevenlabs_api_key:
        raise RuntimeError(
            "ELEVENLABS_API_KEY is required when tts_provider=elevenlabs. "
            "Set it in .env or the process environment."
        )
    _check_stt_language(settings)
    return settings
