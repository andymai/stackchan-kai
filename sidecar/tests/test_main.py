import os
import sys
import types

import httpx
import pytest

from stackchan_sidecar.__main__ import _build_llm, _build_stt
from stackchan_sidecar.config import Settings

from .conftest import TEST_TOKEN


def _settings(**overrides: object) -> Settings:
    base: dict[str, object] = {
        "_env_file": None,
        "SIDECAR_BEARER_TOKEN": TEST_TOKEN,
        "ANTHROPIC_API_KEY": "sk-ant-test",
        "OPENAI_API_KEY": "sk-openai-test",
        "DEEPGRAM_API_KEY": "dg-test",
    }
    base.update(overrides)
    return Settings(**base)  # type: ignore[arg-type]


@pytest.fixture(autouse=True)
def no_provider_settings_in_environment(monkeypatch: pytest.MonkeyPatch) -> None:
    # The settings accept each variable name in lower case and in upper case.
    for name in list(os.environ):
        if name.lower() in ("stt_model", "llm_model", "stt_language"):
            monkeypatch.delenv(name)


@pytest.fixture(autouse=True)
def fake_whisper(monkeypatch: pytest.MonkeyPatch) -> None:
    class FakeWhisperModel:
        def __init__(self, model_name: str, **_: object) -> None:
            self.model_name = model_name
            self.supported_languages = ["en"] if "english" in model_name else ["en", "ja", "yue"]
            self.hf_tokenizer = self

        def token_to_id(self, token: str) -> int | None:
            return None if token == "<|yue|>" and "large-v3" not in self.model_name else 1

    module = types.ModuleType("faster_whisper")
    module.WhisperModel = FakeWhisperModel  # type: ignore[attr-defined]
    monkeypatch.setitem(sys.modules, "faster_whisper", module)
    monkeypatch.delitem(sys.modules, "stackchan_sidecar.stt.faster_whisper", raising=False)


def _model_name(provider: object) -> str:
    model = provider._model  # type: ignore[attr-defined]
    return str(getattr(model, "model_name", model))


@pytest.mark.parametrize(
    ("provider", "expected"),
    [
        ("anthropic", "claude-haiku-4-5"),
        ("openai", "gpt-4o-mini"),
        ("ollama", "llama3.2:3b"),
    ],
)
def test_llm_uses_provider_model_unless_configured(provider: str, expected: str) -> None:
    assert _model_name(_build_llm(_settings(llm_provider=provider))) == expected
    custom = _settings(llm_provider=provider, llm_model="custom-model")
    assert _model_name(_build_llm(custom)) == "custom-model"


@pytest.mark.parametrize(
    ("provider", "expected"),
    [
        ("faster_whisper", "base.en"),
        ("openai", "whisper-1"),
        ("deepgram", "nova-2"),
    ],
)
def test_stt_uses_provider_model_unless_configured(provider: str, expected: str) -> None:
    assert _model_name(_build_stt(_settings(stt_provider=provider))) == expected
    custom = _settings(stt_provider=provider, stt_model="custom-model")
    assert _model_name(_build_stt(custom)) == "custom-model"


def test_default_model_refuses_a_different_language_before_the_download(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    def download(*_: object, **__: object) -> None:
        raise OSError("no network")

    monkeypatch.setattr(sys.modules["faster_whisper"], "WhisperModel", download)
    with pytest.raises(RuntimeError, match=r"base\.en does not know stt_language=ja"):
        _build_stt(_settings(stt_language="ja"))


@pytest.mark.parametrize("model", ["base", "base.en", "my-english-model"])
def test_model_that_does_not_know_cantonese_names_a_model_that_does(model: str) -> None:
    with pytest.raises(RuntimeError, match=f"model {model} .*=yue.*for example large-v3"):
        _build_stt(_settings(stt_language="yue", stt_model=model))


def test_model_with_the_token_for_cantonese_starts() -> None:
    stt = _build_stt(_settings(stt_language="yue", stt_model="large-v3"))

    assert stt._language == "yue"  # type: ignore[attr-defined]


def test_english_only_model_with_a_custom_name_refuses_a_different_language() -> None:
    with pytest.raises(RuntimeError, match="my-english-model does not know stt_language=ja"):
        _build_stt(_settings(stt_language="ja", stt_model="my-english-model"))


@pytest.mark.parametrize(
    ("configured", "expected"),
    [({}, "en"), ({"stt_language": "ja", "stt_model": "base"}, "ja")],
)
@pytest.mark.parametrize("provider", ["faster_whisper", "openai", "deepgram"])
async def test_stt_sends_configured_language(
    monkeypatch: pytest.MonkeyPatch, provider: str, configured: dict[str, str], expected: str
) -> None:
    stt = _build_stt(_settings(stt_provider=provider, **configured))
    sent: list[object] = []

    if provider == "faster_whisper":

        def transcribe(*_: object, **kwargs: object) -> tuple[list[object], None]:
            sent.append(kwargs["language"])
            return [], None

        monkeypatch.setattr(stt._model, "transcribe", transcribe, raising=False)  # type: ignore[attr-defined]
    elif provider == "openai":

        async def create(**kwargs: object) -> types.SimpleNamespace:
            sent.append(kwargs["language"])
            return types.SimpleNamespace(text="")

        monkeypatch.setattr(stt._client.audio.transcriptions, "create", create)  # type: ignore[attr-defined]
    else:

        async def post(
            _self: httpx.AsyncClient, url: str, *, params: dict[str, str], **_: object
        ) -> httpx.Response:
            sent.append(params["language"])
            return httpx.Response(200, json={}, request=httpx.Request("POST", url))

        monkeypatch.setattr(httpx.AsyncClient, "post", post)

    await stt.transcribe(b"\x00\x00" * 800)
    assert sent == [expected]
