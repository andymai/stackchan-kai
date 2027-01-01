"""Unit tests for the Piper TTS provider.

End-to-end synthesis (calling a real `piper` binary with a real
voice model) is covered by on-host smoke tests, not the unit suite —
the model file is ~50 MB and the binary is not in the CI image.
These tests run a small script in place of `piper`, so the wrapping
contract (setup errors, error stages, voice naming, the end of the
process) is pinned everywhere.
"""

from __future__ import annotations

import asyncio
import json
import sys
import tempfile
from pathlib import Path

import pytest

from stackchan_sidecar.tts import PiperProvider, TTSError

# Windows has no `fcntl`, and it does not run the scripts of these tests.
fcntl = pytest.importorskip("fcntl")


def _patch_piper_available(monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.setattr("stackchan_sidecar.tts.piper.shutil.which", lambda _: "/usr/bin/piper")


def _provider_with_script(
    monkeypatch: pytest.MonkeyPatch, tmp_path: Path, script: str, speaker_id: int | None = None
) -> PiperProvider:
    """Return a provider that runs the Python ``script`` as ``piper``."""
    binary = tmp_path / "piper"
    binary.write_text(f"#!{sys.executable}\n{script}")
    binary.chmod(0o755)
    monkeypatch.setattr("stackchan_sidecar.tts.piper.shutil.which", lambda _: str(binary))
    model = tmp_path / "voice.onnx"
    model.write_bytes(b"x")
    return PiperProvider(model_path=model, speaker_id=speaker_id)


@pytest.mark.asyncio
async def test_setup_error_when_binary_missing(
    monkeypatch: pytest.MonkeyPatch, tmp_path: Path
) -> None:
    monkeypatch.setattr("stackchan_sidecar.tts.piper.shutil.which", lambda _: None)
    fake_model = tmp_path / "voice.onnx"
    fake_model.write_bytes(b"x")
    with pytest.raises(TTSError) as exc_info:
        await PiperProvider(model_path=fake_model).synthesize("hello")
    assert exc_info.value.stage == "setup"


@pytest.mark.asyncio
async def test_setup_error_when_model_missing(
    monkeypatch: pytest.MonkeyPatch, tmp_path: Path
) -> None:
    _patch_piper_available(monkeypatch)
    missing = tmp_path / "absent.onnx"
    with pytest.raises(TTSError) as exc_info:
        await PiperProvider(model_path=missing).synthesize("hello")
    assert exc_info.value.stage == "setup"
    assert str(missing) in exc_info.value.detail


@pytest.mark.asyncio
async def test_rejects_empty_text(monkeypatch: pytest.MonkeyPatch, tmp_path: Path) -> None:
    _patch_piper_available(monkeypatch)
    fake_model = tmp_path / "voice.onnx"
    fake_model.write_bytes(b"x")
    provider = PiperProvider(model_path=fake_model)
    with pytest.raises(TTSError, match="empty text"):
        await provider.synthesize("")
    with pytest.raises(TTSError, match="empty text"):
        await provider.synthesize("   \n\t")


@pytest.mark.asyncio
async def test_subprocess_failure_surfaces_as_synthesize_error(
    monkeypatch: pytest.MonkeyPatch, tmp_path: Path
) -> None:
    provider = _provider_with_script(
        monkeypatch, tmp_path, "import sys\nsys.exit('model load failed')"
    )
    with pytest.raises(TTSError) as exc_info:
        await provider.synthesize("hello")
    assert exc_info.value.stage == "synthesize"
    assert "exited 1: model load failed" in exc_info.value.detail


class _HungPiper:
    """A ``piper`` that hangs, directly or in a child of a wrapper script."""

    def __init__(self, monkeypatch: pytest.MonkeyPatch, tmp_path: Path, *, wrapper: bool) -> None:
        self._wav_dir = tmp_path / "wav"
        self._wav_dir.mkdir()
        monkeypatch.setattr(tempfile, "tempdir", str(self._wav_dir))
        self._lock_file = tmp_path / "lock"
        script = (
            f"import fcntl, time\nlock = open({str(self._lock_file)!r}, 'w')\n"
            "fcntl.flock(lock, fcntl.LOCK_EX)\nlock.write('locked')\nlock.flush()\ntime.sleep(60)"
        )
        if wrapper:
            script = f"import subprocess, sys\nsubprocess.run([sys.executable, '-c', {script!r}])"
        self.provider = _provider_with_script(monkeypatch, tmp_path, script)

    async def started(self) -> None:
        async with asyncio.timeout(10):
            while not (self._lock_file.exists() and self._lock_file.read_text()):
                await asyncio.sleep(0.01)

    async def ended(self) -> None:
        """Wait until the process and the temp WAV are gone."""
        async with asyncio.timeout(5):
            while self._is_running() or any(self._wav_dir.iterdir()):
                await asyncio.sleep(0.01)

    def _is_running(self) -> bool:
        # The system releases the lock at the end of a process, also when
        # no parent reaps it.
        with self._lock_file.open() as lock:
            try:
                fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
            except BlockingIOError:
                return True
            return False


@pytest.mark.asyncio
@pytest.mark.parametrize("wrapper", [False, True])
async def test_subprocess_timeout_surfaces_as_synthesize_error(
    monkeypatch: pytest.MonkeyPatch, tmp_path: Path, wrapper: bool
) -> None:
    monkeypatch.setattr("stackchan_sidecar.tts.piper._TIMEOUT_SECONDS", 1.0)
    piper = _HungPiper(monkeypatch, tmp_path, wrapper=wrapper)
    with pytest.raises(TTSError) as exc_info:
        await piper.provider.synthesize("hello")
    assert exc_info.value.stage == "synthesize"
    assert "timed out" in exc_info.value.detail
    await piper.ended()


@pytest.mark.asyncio
@pytest.mark.parametrize("wrapper", [False, True])
async def test_process_ends_when_the_caller_stops_waiting(
    monkeypatch: pytest.MonkeyPatch, tmp_path: Path, wrapper: bool
) -> None:
    piper = _HungPiper(monkeypatch, tmp_path, wrapper=wrapper)
    task = asyncio.create_task(piper.provider.synthesize("hello"))
    await piper.started()
    task.cancel()
    with pytest.raises(asyncio.CancelledError):
        await task
    await piper.ended()


@pytest.mark.asyncio
async def test_speaker_id_passes_through_to_subprocess(
    monkeypatch: pytest.MonkeyPatch, tmp_path: Path
) -> None:
    args_file = tmp_path / "args"
    # The script writes no audio, so the temp WAV stays empty.
    script = f"import json, sys\njson.dump(sys.argv, open({str(args_file)!r}, 'w'))"
    provider = _provider_with_script(monkeypatch, tmp_path, script, speaker_id=3)
    with pytest.raises(TTSError) as exc_info:
        await provider.synthesize("hi")
    assert exc_info.value.stage == "transcode"
    args = json.loads(args_file.read_text())
    assert args[args.index("--speaker") + 1] == "3"
    assert args[args.index("--model") + 1] == str(tmp_path / "voice.onnx")


@pytest.mark.asyncio
@pytest.mark.parametrize(("speaker_id", "voice"), [(None, "voice"), (0, "voice:0"), (3, "voice:3")])
async def test_voice_names_the_model_and_the_speaker(
    monkeypatch: pytest.MonkeyPatch, tmp_path: Path, speaker_id: int | None, voice: str
) -> None:
    script = """
import sys, wave
with wave.open(sys.argv[sys.argv.index("--output_file") + 1], "wb") as w:
    w.setnchannels(1)
    w.setsampwidth(2)
    w.setframerate(16_000)
    w.writeframes(sys.stdin.read().encode() * 160)
"""
    provider = _provider_with_script(monkeypatch, tmp_path, script, speaker_id)
    result = await provider.synthesize("hi")
    assert result.voice == voice
    assert result.pcm == b"hi" * 160
