import pytest

from stackchan_sidecar import config
from stackchan_sidecar.config import load_settings


def test_load_settings_requires_bearer_token(monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.delenv("SIDECAR_BEARER_TOKEN", raising=False)
    monkeypatch.setenv("ANTHROPIC_API_KEY", "sk-ant-test")
    with pytest.raises(RuntimeError, match="SIDECAR_BEARER_TOKEN"):
        load_settings()


def test_load_settings_requires_anthropic_key_when_anthropic_selected(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    monkeypatch.setenv("SIDECAR_BEARER_TOKEN", "tok")
    monkeypatch.delenv("ANTHROPIC_API_KEY", raising=False)
    with pytest.raises(RuntimeError, match="ANTHROPIC_API_KEY"):
        load_settings()


def test_load_settings_returns_settings_when_both_set(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    monkeypatch.setenv("SIDECAR_BEARER_TOKEN", "tok")
    monkeypatch.setenv("ANTHROPIC_API_KEY", "sk-ant-test")
    settings = load_settings()
    assert settings.bearer_token == "tok"
    assert settings.anthropic_api_key == "sk-ant-test"


def test_load_settings_no_anthropic_key_when_ollama_selected(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    monkeypatch.setenv("SIDECAR_BEARER_TOKEN", "tok")
    monkeypatch.delenv("ANTHROPIC_API_KEY", raising=False)
    monkeypatch.setenv("LLM_PROVIDER", "ollama")
    settings = load_settings()
    assert settings.llm_provider == "ollama"


def test_load_settings_requires_openai_key_when_openai_llm_selected(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    monkeypatch.setenv("SIDECAR_BEARER_TOKEN", "tok")
    monkeypatch.setenv("LLM_PROVIDER", "openai")
    monkeypatch.delenv("OPENAI_API_KEY", raising=False)
    with pytest.raises(RuntimeError, match="OPENAI_API_KEY"):
        load_settings()


def test_load_settings_requires_openai_key_when_openai_stt_selected(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    monkeypatch.setenv("SIDECAR_BEARER_TOKEN", "tok")
    monkeypatch.setenv("ANTHROPIC_API_KEY", "sk-ant-test")
    monkeypatch.setenv("STT_PROVIDER", "openai")
    monkeypatch.delenv("OPENAI_API_KEY", raising=False)
    with pytest.raises(RuntimeError, match="OPENAI_API_KEY"):
        load_settings()


def test_load_settings_requires_deepgram_key_when_deepgram_selected(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    monkeypatch.setenv("SIDECAR_BEARER_TOKEN", "tok")
    monkeypatch.setenv("ANTHROPIC_API_KEY", "sk-ant-test")
    monkeypatch.setenv("STT_PROVIDER", "deepgram")
    monkeypatch.delenv("DEEPGRAM_API_KEY", raising=False)
    with pytest.raises(RuntimeError, match="DEEPGRAM_API_KEY"):
        load_settings()


@pytest.fixture
def stt_environment(monkeypatch: pytest.MonkeyPatch) -> pytest.MonkeyPatch:
    for name in ("SIDECAR_BEARER_TOKEN", "ANTHROPIC_API_KEY", "OPENAI_API_KEY", "DEEPGRAM_API_KEY"):
        monkeypatch.setenv(name, "test")
    return monkeypatch


@pytest.mark.parametrize(
    ("provider", "language"),
    [
        ("faster_whisper", "ja"),
        ("faster_whisper", "yue"),
        ("openai", "ja"),
        ("deepgram", "ja"),
        ("deepgram", "pt-BR"),
        ("deepgram", "multi"),
        ("deepgram", "zu"),
    ],
)
def test_load_settings_accepts_the_languages_of_the_provider(
    stt_environment: pytest.MonkeyPatch, provider: str, language: str
) -> None:
    stt_environment.setenv("STT_PROVIDER", provider)
    stt_environment.setenv("STT_LANGUAGE", language)
    assert load_settings().stt_language == language


@pytest.mark.parametrize(
    ("provider", "language"),
    [
        *[(p, bad) for p in ("faster_whisper", "openai", "deepgram") for bad in ("jp", "EN", "")],
        ("faster_whisper", "en-US"),
        ("openai", "multi"),
        ("openai", "zu"),
        ("deepgram", "en-"),
        ("deepgram", "en-XX"),
        ("deepgram", "multi-US"),
    ],
)
def test_load_settings_refuses_an_unknown_language(
    stt_environment: pytest.MonkeyPatch, provider: str, language: str
) -> None:
    stt_environment.setenv("STT_PROVIDER", provider)
    stt_environment.setenv("STT_LANGUAGE", language)
    with pytest.raises(RuntimeError, match=f"stt_language={language!r} .*={provider}"):
        load_settings()


def test_whisper_languages_match_the_library() -> None:
    from faster_whisper.tokenizer import _LANGUAGE_CODES

    assert set(_LANGUAGE_CODES) == set(config._WHISPER_LANGUAGES.split())


def test_each_distil_model_of_the_library_is_known_as_english() -> None:
    from faster_whisper.utils import _MODELS

    from stackchan_sidecar.stt.faster_whisper import _is_english_model

    distil = {name: repo for name, repo in _MODELS.items() if name.startswith("distil-")}
    assert distil
    for name in (*distil, *distil.values()):
        assert _is_english_model(name), name
