"""Unit tests for the kws_trainer.recorder primitives.

Tests focus on the pure functions — frame accumulation, WAV header
shape, silence helper — so they run without a live UDP socket. The
``record`` function itself is exercised via an integration test that
sends frames over a loopback socket.
"""

from __future__ import annotations

import errno
import io
import logging
import os
import socket
import struct
import threading
import time
import wave
from collections.abc import Iterator
from contextlib import contextmanager
from pathlib import Path

import pytest

from kws_trainer.cli.record import main
from kws_trainer.recorder import (
    CHANNELS,
    FRAME_BYTES,
    FRAME_SAMPLES,
    SAMPLE_RATE_HZ,
    SAMPLE_WIDTH_BYTES,
    RecordingStats,
    accumulate_frame,
    record,
    silence_pcm,
    write_wav,
    write_wav_to_bytes,
)


def _frame(value: int = 0) -> bytes:
    return struct.pack(f"<{FRAME_SAMPLES}h", *([value] * FRAME_SAMPLES))


@contextmanager
def _sender(packets: list[tuple[str, bytes]], target: str = "127.0.0.1") -> Iterator[int]:
    """Send each (sender address, payload) to the free port that this gives."""
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as probe:
        probe.bind(("127.0.0.1", 0))
        port: int = probe.getsockname()[1]

    def send() -> None:
        # The recorder needs time to bind the port.
        time.sleep(0.1)
        for address, payload in packets:
            with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as s:
                s.setsockopt(socket.SOL_SOCKET, socket.SO_BROADCAST, 1)
                s.bind((address, 0))
                s.sendto(payload, (target, port))

    thread = threading.Thread(target=send, daemon=True)
    thread.start()
    yield port
    thread.join(timeout=1.0)


class TestAccumulateFrame:
    def test_accepts_correctly_sized_frame(self) -> None:
        buf = bytearray()
        stats = RecordingStats()
        accumulate_frame(buf, _frame(100), stats)
        assert len(buf) == FRAME_BYTES
        assert stats.frames_received == 1
        assert stats.samples_written == FRAME_SAMPLES
        assert stats.unexpected_payloads == 0

    def test_drops_short_payload(self) -> None:
        buf = bytearray()
        stats = RecordingStats()
        accumulate_frame(buf, b"\x00" * 100, stats)
        assert len(buf) == 0
        assert stats.frames_received == 0
        assert stats.unexpected_payloads == 1
        assert stats.unexpected_sizes == [100]

    def test_drops_oversize_payload(self) -> None:
        buf = bytearray()
        stats = RecordingStats()
        accumulate_frame(buf, b"\x00" * (FRAME_BYTES + 1), stats)
        assert len(buf) == 0
        assert stats.frames_received == 0
        assert stats.unexpected_payloads == 1

    def test_dedupes_unexpected_sizes(self) -> None:
        # Same wrong size showing up repeatedly shouldn't bloat the
        # diagnostic list — bounded record so a broadcast storm can't
        # leak memory.
        buf = bytearray()
        stats = RecordingStats()
        for _ in range(50):
            accumulate_frame(buf, b"\x00" * 200, stats)
        assert stats.unexpected_payloads == 50
        assert stats.unexpected_sizes == [200]

    def test_caps_distinct_size_diagnostic(self) -> None:
        buf = bytearray()
        stats = RecordingStats()
        # 20 distinct sizes; the helper should remember the first 16.
        for size in range(100, 120):
            accumulate_frame(buf, b"\x00" * size, stats)
        assert len(stats.unexpected_sizes) == 16

    def test_multiple_frames_concatenate(self) -> None:
        buf = bytearray()
        stats = RecordingStats()
        accumulate_frame(buf, _frame(1), stats)
        accumulate_frame(buf, _frame(2), stats)
        accumulate_frame(buf, _frame(3), stats)
        assert len(buf) == 3 * FRAME_BYTES
        assert stats.frames_received == 3
        assert stats.samples_written == 3 * FRAME_SAMPLES


class TestWavWriter:
    def test_round_trip_silence(self, tmp_path: Path) -> None:
        pcm = silence_pcm(1.0)
        path = tmp_path / "out.wav"
        write_wav(pcm, str(path))
        with wave.open(str(path), "rb") as r:
            assert r.getnchannels() == CHANNELS
            assert r.getsampwidth() == SAMPLE_WIDTH_BYTES
            assert r.getframerate() == SAMPLE_RATE_HZ
            assert r.getnframes() == SAMPLE_RATE_HZ
            # Whole file reads back as silence.
            assert r.readframes(r.getnframes()) == pcm

    def test_refuses_empty(self, tmp_path: Path) -> None:
        with pytest.raises(ValueError, match="empty"):
            write_wav(b"", str(tmp_path / "out.wav"))

    def test_in_memory_writer_emits_riff_header(self) -> None:
        pcm = silence_pcm(0.1)
        wav_bytes = write_wav_to_bytes(pcm)
        # RIFF header + WAVE form-type — sanity that we're producing
        # something a downstream wave reader can parse.
        assert wav_bytes[:4] == b"RIFF"
        assert wav_bytes[8:12] == b"WAVE"
        # Round-trip through wave.open to confirm the format chunk is
        # well-formed.
        with wave.open(io.BytesIO(wav_bytes), "rb") as r:
            assert r.getnchannels() == CHANNELS
            assert r.getframerate() == SAMPLE_RATE_HZ
            assert r.getsampwidth() == SAMPLE_WIDTH_BYTES

    def test_truncates_trailing_partial_sample(self, tmp_path: Path) -> None:
        # 3 bytes = 1 whole s16 sample + 1 dangling byte. The writer
        # should drop the dangling byte rather than corrupt the WAV.
        path = tmp_path / "out.wav"
        write_wav(b"\x00\x00\x7f", str(path))
        with wave.open(str(path), "rb") as r:
            assert r.getnframes() == 1

    def test_single_partial_byte_refuses(self, tmp_path: Path) -> None:
        # 1 byte = no whole samples after truncation. The empty-after-
        # truncation case should raise the same error a 0-byte input
        # does, not silently emit a zero-frame WAV.
        with pytest.raises(ValueError, match="empty"):
            write_wav(b"\x7f", str(tmp_path / "out.wav"))


class TestSilenceHelper:
    def test_zero_duration_returns_empty(self) -> None:
        assert silence_pcm(0) == b""

    def test_one_second_is_16k_samples(self) -> None:
        pcm = silence_pcm(1.0)
        assert len(pcm) == SAMPLE_RATE_HZ * SAMPLE_WIDTH_BYTES
        assert pcm == b"\x00" * len(pcm)


class TestRecordIntegration:
    """End-to-end test that drives ``record`` with real loopback UDP.

    Picks an OS-assigned port to avoid collisions with anything else
    running on the test host (CI / dev machine).
    """

    def test_record_captures_frames_sent_to_loopback(self) -> None:
        # Bind a probe socket to grab a free port, hand it to record().
        # We use a Thread that fires three frames at 127.0.0.1:<port>
        # then quits.
        probe = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        probe.bind(("127.0.0.1", 0))
        port = probe.getsockname()[1]
        probe.close()

        def sender() -> None:
            # Tiny pause so the recorder's bind happens first; without
            # it, the first datagram might land before the receiver
            # socket exists and silently disappear.
            time.sleep(0.1)
            with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as s:
                for value in (10, 20, 30):
                    s.sendto(_frame(value), ("127.0.0.1", port))
                    time.sleep(0.05)

        t = threading.Thread(target=sender, daemon=True)
        t.start()

        pcm, stats = record(
            listen_port=port,
            duration_seconds=0.5,
            source="127.0.0.1",
            bind_addr="127.0.0.1",
        )
        t.join(timeout=1.0)

        assert stats.frames_received == 3, stats
        assert stats.unexpected_payloads == 0
        assert len(pcm) == 3 * FRAME_BYTES

    def test_record_ignores_wrong_sized_datagrams(self) -> None:
        probe = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        probe.bind(("127.0.0.1", 0))
        port = probe.getsockname()[1]
        probe.close()

        def sender() -> None:
            time.sleep(0.1)
            with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as s:
                s.sendto(_frame(0), ("127.0.0.1", port))  # good
                s.sendto(b"hello", ("127.0.0.1", port))  # nonsense
                s.sendto(_frame(0), ("127.0.0.1", port))  # good

        t = threading.Thread(target=sender, daemon=True)
        t.start()

        pcm, stats = record(
            listen_port=port,
            duration_seconds=0.5,
            source="127.0.0.1",
            bind_addr="127.0.0.1",
        )
        t.join(timeout=1.0)

        assert stats.frames_received == 2
        assert stats.unexpected_payloads == 1
        assert len(pcm) == 2 * FRAME_BYTES

    def test_record_takes_only_the_frames_of_the_source(self) -> None:
        with _sender([("127.0.0.1", _frame(1)), ("127.0.0.2", _frame(2))]) as port:
            pcm, stats = record(
                listen_port=port, duration_seconds=0.5, source="127.0.0.1", bind_addr="127.0.0.1"
            )
        assert pcm == _frame(1)
        assert stats.refused_packets == 1
        assert stats.refused_senders == ["127.0.0.2"]

    def test_record_reads_no_more_than_one_byte_after_a_frame(self) -> None:
        with _sender([("127.0.0.1", b"\0" * 60_000), ("127.0.0.1", _frame(1))]) as port:
            pcm, stats = record(
                listen_port=port, duration_seconds=0.5, source="127.0.0.1", bind_addr="127.0.0.1"
            )
        assert pcm == _frame(1)
        assert stats.unexpected_sizes == [FRAME_BYTES + 1]

    def test_record_continues_after_the_windows_error_for_a_large_datagram(
        self, monkeypatch: pytest.MonkeyPatch
    ) -> None:
        class Socket(socket.socket):
            def recvfrom(self, bufsize: int, flags: int = 0) -> tuple[bytes, tuple[str, int]]:
                payload, sender = super().recvfrom(65_535, flags)
                if len(payload) > bufsize:
                    raise OSError(errno.EMSGSIZE, "message too long")
                return payload, sender

        monkeypatch.setattr("kws_trainer.recorder.socket.socket", Socket)
        with _sender([("127.0.0.1", b"\0" * 60_000), ("127.0.0.1", _frame(1))]) as port:
            pcm, stats = record(
                listen_port=port, duration_seconds=0.5, source="127.0.0.1", bind_addr="127.0.0.1"
            )
        assert pcm == _frame(1)
        assert stats.unexpected_sizes == [FRAME_BYTES + 1]

    def test_record_with_zero_duration_rejects(self) -> None:
        with pytest.raises(ValueError, match="duration"):
            record(listen_port=1, duration_seconds=0, source="127.0.0.1", bind_addr="127.0.0.1")


class TestRecordCli:
    def _args(self, port: int, output: Path) -> list[str]:
        return ["--listen-port", str(port), "--duration", "0.5", "--output", str(output)]

    def test_writes_the_audio_of_the_source(
        self, tmp_path: Path, caplog: pytest.LogCaptureFixture
    ) -> None:
        caplog.set_level(logging.INFO)
        output = tmp_path / "out.wav"
        with _sender([("127.0.0.2", _frame(2)), ("127.0.0.1", _frame(1))]) as port:
            assert main(["--source", "localhost", *self._args(port, output)]) == 0
        assert f"listening on 127.0.0.1:{port} " in caplog.text
        with wave.open(str(output), "rb") as r:
            assert r.readframes(r.getnframes()) == _frame(1)

    def test_names_the_sender_when_the_source_is_wrong(
        self, tmp_path: Path, caplog: pytest.LogCaptureFixture
    ) -> None:
        output = tmp_path / "out.wav"
        with _sender([("127.0.0.2", _frame(2))]) as port:
            args = ["--bind-addr", "0.0.0.0", *self._args(port, output)]
            assert main(["--source", "127.0.0.1", *args]) == 2
        assert "senders seen: 127.0.0.2" in caplog.text
        assert f"target is a reachable <host>:{port}, " in caplog.text
        assert not output.exists()

    @pytest.mark.parametrize(
        ("target", "bind_addr"), [("127.0.0.2", "127.0.0.2"), ("127.255.255.255", "0.0.0.0")]
    )
    def test_names_the_listen_address_when_the_target_has_a_different_one(
        self, tmp_path: Path, caplog: pytest.LogCaptureFixture, target: str, bind_addr: str
    ) -> None:
        output = tmp_path / "out.wav"
        with _sender([("127.0.0.1", _frame(1))], target) as port:
            assert main(["--source", "127.0.0.1", *self._args(port, output)]) == 2
        assert f"received on 127.0.0.1:{port}; " in caplog.text
        assert f"target is 127.0.0.1:{port}, " in caplog.text
        assert "a different address of this host, set --bind-addr to it" in caplog.text
        assert "a broadcast address, set --bind-addr to 0.0.0.0" in caplog.text

        with _sender([("127.0.0.1", _frame(1))], target) as port:
            args = ["--bind-addr", bind_addr, *self._args(port, output)]
            assert main(["--source", "127.0.0.1", *args]) == 0

    def test_reports_other_packets_when_no_audio_arrives(
        self, tmp_path: Path, caplog: pytest.LogCaptureFixture
    ) -> None:
        with _sender([("127.0.0.1", b"\0" * 60_000)]) as port:
            assert main(["--source", "127.0.0.1", *self._args(port, tmp_path / "out.wav")]) == 2
        assert "dropped 1 non-audio UDP payload(s)" in caplog.text

    def test_names_a_source_that_the_host_cannot_reach(
        self, tmp_path: Path, caplog: pytest.LogCaptureFixture
    ) -> None:
        # Linux refuses a route to the broadcast address without an option.
        args = self._args(5005, tmp_path / "out.wav")
        assert main(["--source", "255.255.255.255", *args]) == 2
        assert "cannot reach --source 255.255.255.255" in caplog.text

    def test_names_a_bind_address_that_is_not_on_this_host(
        self, tmp_path: Path, caplog: pytest.LogCaptureFixture
    ) -> None:
        # RFC 5737 keeps this address for documentation.
        args = ["--bind-addr", "192.0.2.1", *self._args(0, tmp_path / "out.wav")]
        assert main(["--source", "127.0.0.1", *args]) == 2
        errors = [r.getMessage() for r in caplog.records if r.levelno == logging.ERROR]
        assert len(errors) == 1
        assert "cannot listen on 192.0.2.1:0 (--bind-addr, --listen-port)" in errors[0]
        assert os.strerror(errno.EADDRNOTAVAIL) in errors[0]

    def test_names_a_port_that_is_out_of_range(
        self, tmp_path: Path, caplog: pytest.LogCaptureFixture
    ) -> None:
        assert main(["--source", "127.0.0.1", *self._args(65_536, tmp_path / "out.wav")]) == 2
        assert "cannot listen on 127.0.0.1:65536 " in caplog.text

    def test_does_not_blame_the_options_for_a_receive_error(
        self, tmp_path: Path, monkeypatch: pytest.MonkeyPatch, caplog: pytest.LogCaptureFixture
    ) -> None:
        class Socket(socket.socket):
            def recvfrom(self, bufsize: int, flags: int = 0) -> tuple[bytes, tuple[str, int]]:
                raise OSError(errno.ENETDOWN, "network is down")

        monkeypatch.setattr("kws_trainer.recorder.socket.socket", Socket)
        with pytest.raises(OSError, match="network is down"):
            main(["--source", "127.0.0.1", *self._args(0, tmp_path / "out.wav")])
        assert "cannot listen" not in caplog.text

    def test_names_a_port_that_is_in_use(
        self, tmp_path: Path, caplog: pytest.LogCaptureFixture
    ) -> None:
        with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as other:
            other.bind(("127.0.0.1", 0))
            port = other.getsockname()[1]
            assert main(["--source", "127.0.0.1", *self._args(port, tmp_path / "out.wav")]) == 2
        assert f"cannot listen on 127.0.0.1:{port} " in caplog.text

    def test_refuses_a_bind_address_with_no_address(
        self, tmp_path: Path, capsys: pytest.CaptureFixture[str]
    ) -> None:
        args = ["--bind-addr", "no-such-host.invalid", *self._args(5005, tmp_path / "out.wav")]
        with pytest.raises(SystemExit) as stop:
            main(["--source", "127.0.0.1", *args])
        assert stop.value.code == 2
        error = capsys.readouterr().err
        assert "argument --bind-addr: no IPv4 address for 'no-such-host.invalid'" in error

    @pytest.mark.parametrize(
        ("bind_addr", "expected"), [("0", "0.0.0.0"), ("0.0.0.0", "0.0.0.0"), ("", "127.0.0.1")]
    )
    def test_short_form_of_the_any_address_gets_the_same_text(
        self,
        tmp_path: Path,
        monkeypatch: pytest.MonkeyPatch,
        caplog: pytest.LogCaptureFixture,
        bind_addr: str,
        expected: str,
    ) -> None:
        used: list[object] = []

        def no_audio(**kwargs: object) -> tuple[bytes, RecordingStats]:
            used.append(kwargs["bind_addr"])
            return b"", RecordingStats()

        monkeypatch.setattr("kws_trainer.cli.record.record", no_audio)
        args = ["--bind-addr", bind_addr, *self._args(5005, tmp_path / "out.wav")]
        assert main(["--source", "127.0.0.1", *args]) == 2
        assert used == [expected]
        assert ("set --bind-addr to 0.0.0.0" in caplog.text) == (expected != "0.0.0.0")

    @pytest.mark.parametrize("source", ["", "0.0.0.0", "no-such-robot.invalid"])
    def test_refuses_a_source_with_no_address(
        self, tmp_path: Path, capsys: pytest.CaptureFixture[str], source: str
    ) -> None:
        with pytest.raises(SystemExit):
            main(["--source", source, *self._args(5005, tmp_path / "out.wav")])
        assert f"argument --source: no IPv4 address for {source!r}" in capsys.readouterr().err

    def test_needs_the_address_of_the_robot(
        self, tmp_path: Path, capsys: pytest.CaptureFixture[str]
    ) -> None:
        with pytest.raises(SystemExit):
            main(self._args(5005, tmp_path / "out.wav"))
        assert "required: --source" in capsys.readouterr().err
