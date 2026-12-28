from __future__ import annotations

import json
import wave
from pathlib import Path

import pytest

from kws_trainer.cli.build_dataset import main
from kws_trainer.recorder import SAMPLE_RATE_HZ


@pytest.fixture
def samples(tmp_path: Path) -> Path:
    root = tmp_path / "samples"
    root.mkdir()
    for i in range(8):
        with wave.open(str(root / f"positive-{i:03d}.wav"), "wb") as w:
            w.setnchannels(1)
            w.setsampwidth(2)
            w.setframerate(SAMPLE_RATE_HZ)
            w.writeframes(b"\x00\x00" * SAMPLE_RATE_HZ)
    return root


@pytest.mark.parametrize("fractions", [("2.0", "0.15"), ("0.15", "-0.1"), ("0.6", "0.5")])
def test_bad_fractions_exit_two(
    samples: Path,
    tmp_path: Path,
    capsys: pytest.CaptureFixture[str],
    fractions: tuple[str, str],
) -> None:
    output = tmp_path / "manifest.json"
    code = main(
        [
            *("--input", str(samples), "--output", str(output)),
            *("--val-fraction", fractions[0], "--test-fraction", fractions[1]),
        ]
    )
    assert code == 2
    assert capsys.readouterr().err.startswith("error: ")
    assert not output.exists()


def test_output_folder_is_created(samples: Path, tmp_path: Path) -> None:
    output = tmp_path / "new" / "folder" / "manifest.json"
    assert main(["--input", str(samples), "--output", str(output)]) == 0
    assert json.loads(output.read_text())["summary"]["val"] == {"positive": 1}
