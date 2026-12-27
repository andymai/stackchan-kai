import os
import sys
import types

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
def no_model_in_environment(monkeypatch: pytest.MonkeyPatch) -> None:
    # The settings accept each variable name in lower case and in upper case.
    for name in list(os.environ):
        if name.lower() in ("stt_model", "llm_model"):
            monkeypatch.delenv(name)


@pytest.fixture(autouse=True)
def fake_whisper(monkeypatch: pytest.MonkeyPatch) -> None:
    class FakeWhisperModel:
        def __init__(self, model_name: str, **_: object) -> None:
            self.model_name = model_name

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
