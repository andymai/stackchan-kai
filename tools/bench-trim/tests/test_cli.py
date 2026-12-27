from __future__ import annotations

import io
from pathlib import Path

import pytest

from bench_trim.cli.trim import main


def _rows(axis: str, deltas: dict[float, float]) -> str:
    return "".join(
        f"1200 ms bench {axis}: cmd={cmd:.2f} raw_pos=512 "
        f"actual_deg={cmd + delta:+.2f} delta={delta:+.2f}\n"
        for cmd, delta in deltas.items()
    )


def _run(tmp_path: Path, capture: str, *args: str) -> int:
    log = tmp_path / "bench.log"
    log.write_text(capture, encoding="utf-8")
    return main(["--input", str(log), *args])


OFFSET = {-20.0: 5.0, 0.0: 5.0, 20.0: 5.0}


def test_constant_offset_exits_zero_with_new_trims(
    tmp_path: Path, capsys: pytest.CaptureFixture[str]
) -> None:
    capture = _rows("pan", OFFSET) + _rows("tilt", OFFSET)
    assert _run(tmp_path, capture, "--pan-trim", "1.5") == 0
    out = capsys.readouterr().out
    assert "suggested head.pan_trim_deg: -3.50" in out
    assert "suggested head.tilt_trim_deg: +44.00" in out
    assert out.count("verdict: PASS") == 2


def test_noisy_axis_exits_one_with_suggestion(
    tmp_path: Path, capsys: pytest.CaptureFixture[str]
) -> None:
    capture = _rows("pan", {-20.0: 0.0, 0.0: 5.0, 20.0: 10.0})
    assert _run(tmp_path, capture) == 1
    out = capsys.readouterr().out
    assert "suggested head.pan_trim_deg: -5.00" in out
    assert "verdict: WARN (out of tolerance)" in out
    assert _run(tmp_path, capture, "--tolerance", "5") == 0


def test_flipped_axis_exits_one_without_suggestion(
    tmp_path: Path, capsys: pytest.CaptureFixture[str]
) -> None:
    capture = _rows("pan", {-20.0: 40.0, 0.0: 0.0, 20.0: -40.0})
    assert _run(tmp_path, capture) == 1
    out = capsys.readouterr().out
    assert "Flip PAN_DIRECTION" in out
    assert "suggested" not in out


def test_two_steps_are_too_few_for_a_suggestion(
    tmp_path: Path, capsys: pytest.CaptureFixture[str]
) -> None:
    capture = _rows("tilt", {0.0: 5.0, 20.0: 5.0})
    assert _run(tmp_path, capture) == 1
    assert "cannot suggest a head.tilt_trim_deg value" in capsys.readouterr().out
    # One axis with too few steps does not fail a sweep of the other axis.
    assert _run(tmp_path, capture + _rows("pan", OFFSET)) == 0


def test_dropped_and_unparsed_rows_are_reported(
    tmp_path: Path, capsys: pytest.CaptureFixture[str]
) -> None:
    capture = _rows("pan", OFFSET) + "bench pan: read_position timed out at cmd=5\nbench pan: cmd="
    assert _run(tmp_path, capture) == 0
    assert "dropped 1 failed step(s), 1 unparsed row(s)" in capsys.readouterr().out


def test_capture_without_steps_exits_two(
    tmp_path: Path, capsys: pytest.CaptureFixture[str]
) -> None:
    assert _run(tmp_path, "1000 ms INFO unrelated\n") == 2
    assert "no parseable bench steps" in capsys.readouterr().err


def test_missing_input_exits_two(tmp_path: Path) -> None:
    assert main(["--input", str(tmp_path / "nope.log")]) == 2


def test_reads_stdin_without_input(monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.setattr("sys.stdin", io.StringIO(_rows("pan", OFFSET)))
    assert main([]) == 0
