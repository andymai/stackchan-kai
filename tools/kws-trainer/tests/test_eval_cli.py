from __future__ import annotations

from pathlib import Path

import pytest

from kws_trainer.cli.eval import main


@pytest.mark.parametrize("content", [b"", b"this is not a WAV file"])
def test_unreadable_wav_exits_two(
    tmp_path: Path,
    monkeypatch: pytest.MonkeyPatch,
    capsys: pytest.CaptureFixture[str],
    content: bytes,
) -> None:
    monkeypatch.setattr("kws_trainer.cli.eval.load_interpreter", lambda _: object())
    model = tmp_path / "wakeword.tflite"
    model.touch()
    clip = tmp_path / "clip.wav"
    clip.write_bytes(content)
    assert main(["--model", str(model), "--input", str(clip)]) == 2
    assert f"error: {clip} is not a readable WAV" in capsys.readouterr().err
