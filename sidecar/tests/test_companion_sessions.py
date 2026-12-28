from __future__ import annotations

import time

import pytest

from stackchan_sidecar.companion_sessions import CompanionSessions


def test_ended_sessions_are_removed(monkeypatch: pytest.MonkeyPatch) -> None:
    now = [100.0]
    monkeypatch.setattr(time, "monotonic", lambda: now[0])
    sessions = CompanionSessions(max_age_seconds=10.0)
    first = sessions.open()
    now[0] += 5.0
    second = sessions.open()
    now[0] += 5.0
    assert not sessions.is_open(first)
    assert sessions.is_open(second)
    assert list(sessions._ends) == [second]


@pytest.mark.parametrize("value", ["", "wrong", "t\xf6ken"])
def test_unknown_value_is_not_a_session(value: str) -> None:
    sessions = CompanionSessions(max_age_seconds=10.0)
    sessions.open()
    assert not sessions.is_open(value)
