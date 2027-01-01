"""``kws-record`` CLI — capture a fixed-duration WAV from a running
firmware's ``audio_debug_udp_target`` stream.

Operator workflow:

1. Set ``behavior.audio_debug_udp_target = "<this-host-ip>:5005"`` in
   ``STACKCHAN.RON`` and reboot the device.
2. Run ``kws-record --source stackchan.local --listen-port 5005
   --duration 5 --output sample.wav``.
3. Speak the wake phrase during the recording window.
4. Repeat to build a dataset for the eventual training step.
"""

from __future__ import annotations

import argparse
import logging
import socket
import sys
from collections.abc import Sequence

from kws_trainer.recorder import (
    FRAME_BYTES,
    FRAME_SAMPLES,
    SAMPLE_RATE_HZ,
    BindError,
    local_address_for,
    record,
    write_wav,
)

_LOG = logging.getLogger("kws_trainer.cli.record")

_ANY_ADDRESS = "0.0.0.0"


def _resolve(host: str) -> str:
    try:
        return socket.gethostbyname(host)
    except OSError as e:
        raise argparse.ArgumentTypeError(f"no IPv4 address for {host!r}: {e}") from e


def _ipv4_address(host: str) -> str:
    address = _resolve(host)
    # An empty name, for example from an unset shell variable, has this address.
    if address == _ANY_ADDRESS:
        raise argparse.ArgumentTypeError(f"no IPv4 address for {host!r}")
    return address


def _bind_address(host: str) -> str:
    # An empty value selects the default.
    if not host:
        return ""
    # Not each system resolves the short form.
    return _ANY_ADDRESS if host == "0" else _resolve(host)


def build_parser() -> argparse.ArgumentParser:
    p = argparse.ArgumentParser(
        prog="kws-record",
        description=(
            "Capture a fixed-duration WAV from a stackchan-kai device's "
            "audio_debug_udp_target stream."
        ),
    )
    p.add_argument(
        "--source",
        type=_ipv4_address,
        required=True,
        help="IPv4 address or host name of the robot. The recorder refuses "
        "the packets of each other sender.",
    )
    p.add_argument(
        "--listen-port",
        type=int,
        required=True,
        help="UDP port to bind. Must match the port half of the firmware's "
        "behavior.audio_debug_udp_target value.",
    )
    p.add_argument(
        "--duration",
        type=float,
        default=5.0,
        help="Recording window in seconds (default: 5.0).",
    )
    p.add_argument(
        "--output",
        required=True,
        help="WAV file to write. 16 kHz mono s16 LE — the format "
        "microWakeWord's training pipeline ingests directly.",
    )
    p.add_argument(
        "--bind-addr",
        type=_bind_address,
        help="Local address to bind. Default: the address of this host on "
        "the route to --source. Set it if audio_debug_udp_target names a "
        "different address of this host, or to 0.0.0.0 if it names a "
        "broadcast address.",
    )
    p.add_argument(
        "-v",
        "--verbose",
        action="store_true",
        help="Log every dropped non-audio payload (useful for diagnosing "
        "wrong-port / multi-tenant networks).",
    )
    return p


def main(argv: Sequence[str] | None = None) -> int:
    args = build_parser().parse_args(argv)
    logging.basicConfig(
        level=logging.DEBUG if args.verbose else logging.INFO,
        format="%(asctime)s %(levelname)s %(name)s: %(message)s",
    )

    try:
        bind_addr = args.bind_addr or local_address_for(args.source)
    except OSError as e:
        _LOG.error("this host cannot reach --source %s: %s", args.source, e)
        return 2

    _LOG.info(
        "listening on %s:%d for the audio of %s for %.1fs — speak the wake phrase",
        bind_addr,
        args.listen_port,
        args.source,
        args.duration,
    )
    try:
        pcm, stats = record(
            listen_port=args.listen_port,
            duration_seconds=args.duration,
            source=args.source,
            bind_addr=bind_addr,
        )
    except BindError as e:
        _LOG.error(
            "cannot listen on %s:%d (--bind-addr, --listen-port): %s",
            bind_addr,
            args.listen_port,
            e,
        )
        return 2

    if stats.refused_packets > 0:
        _LOG.warning(
            "refused %d packet(s) that did not come from %s (senders seen: %s)",
            stats.refused_packets,
            args.source,
            ", ".join(stats.refused_senders),
        )

    if stats.unexpected_payloads > 0:
        _LOG.warning(
            "dropped %d non-audio UDP payload(s) (sizes seen: %s, where %d is each larger size)",
            stats.unexpected_payloads,
            stats.unexpected_sizes,
            FRAME_BYTES + 1,
        )

    if stats.frames_received == 0:
        target = f"{bind_addr}:{args.listen_port}"
        hint = (
            ". If the target names a different address of this host, set --bind-addr "
            "to it. If it names a broadcast address, set --bind-addr to 0.0.0.0"
        )
        if bind_addr == _ANY_ADDRESS:
            target, hint = f"a reachable <host>:{args.listen_port}", ""
        _LOG.error(
            "no audio frames received on %s:%d; check that %s is the address of "
            "the robot, that the firmware's behavior.audio_debug_udp_target is "
            "%s, and that no firewall is dropping UDP%s",
            bind_addr,
            args.listen_port,
            args.source,
            target,
            hint,
        )
        return 2

    # Compare what arrived vs what we expected from the firmware's
    # nominal 50 frames/sec cadence. Surfaced as a warn so the
    # operator sees obvious drops; not an error since one or two
    # missing frames on a busy LAN is normal.
    expected_frames = int(args.duration * SAMPLE_RATE_HZ / FRAME_SAMPLES)
    if stats.frames_received < expected_frames * 0.95:
        _LOG.warning(
            "received %d/%d expected frames (%.0f%%) — UDP loss?",
            stats.frames_received,
            expected_frames,
            100.0 * stats.frames_received / expected_frames,
        )

    write_wav(bytes(pcm), args.output)
    _LOG.info(
        "wrote %s — %d frames (%.2f s of audio captured in %.2f s window)",
        args.output,
        stats.frames_received,
        stats.samples_written / SAMPLE_RATE_HZ,
        stats.elapsed_seconds,
    )
    return 0


if __name__ == "__main__":  # pragma: no cover
    sys.exit(main())
