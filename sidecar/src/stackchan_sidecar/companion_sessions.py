"""Sign-in sessions of the companion page, in memory."""

import secrets
import time


class CompanionSessions:
    """Open sessions, each with its own random value and its own end.

    A restart of the sidecar ends all of them. At the limit, a new
    sign-in ends the oldest session.
    """

    def __init__(self, *, max_age_seconds: float, max_sessions: int = 64) -> None:
        self._max_age_seconds = max_age_seconds
        self._max_sessions = max_sessions
        # Each session has the same length, so the insertion order is
        # also the order of the ends.
        self._ends: dict[str, float] = {}

    def open(self) -> str:
        self._remove_ended()
        while len(self._ends) >= self._max_sessions:
            del self._ends[next(iter(self._ends))]
        session = secrets.token_urlsafe(32)
        self._ends[session] = time.monotonic() + self._max_age_seconds
        return session

    def is_open(self, presented: str) -> bool:
        self._remove_ended()
        found = False
        # Compare with every session, so the duration does not depend on
        # the one that matches.
        for session in self._ends:
            found |= secrets.compare_digest(presented.encode(), session.encode())
        return found

    def _remove_ended(self) -> None:
        now = time.monotonic()
        self._ends = {session: end for session, end in self._ends.items() if now < end}
