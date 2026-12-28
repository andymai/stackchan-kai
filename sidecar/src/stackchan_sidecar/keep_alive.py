"""HTTP client for the cloud providers, with a connection that stays open
between two replies."""

from __future__ import annotations

from typing import Any, Protocol, runtime_checkable

import httpx

# The httpx default of 5 s is shorter than the pause between two replies.
_KEEPALIVE_SECONDS = 60.0
_MAX_IDLE_CONNECTIONS = 4


@runtime_checkable
class HoldsConnection(Protocol):
    async def aclose(self) -> None: ...


class KeepAliveClient:
    def __init__(self, *, timeout_seconds: float) -> None:
        self._timeout_seconds = timeout_seconds
        self._client = httpx.AsyncClient(
            timeout=timeout_seconds,
            limits=httpx.Limits(
                max_keepalive_connections=_MAX_IDLE_CONNECTIONS,
                keepalive_expiry=_KEEPALIVE_SECONDS,
            ),
        )

    async def post(self, url: str, **kwargs: Any) -> httpx.Response:
        can_send_again = True

        async def trace(event: str, _info: object) -> None:
            nonlocal can_send_again
            if event.endswith(("connect_tcp.started", "receive_response_headers.complete")):
                can_send_again = False

        try:
            return await self._client.post(url, extensions={"trace": trace}, **kwargs)
        except (httpx.ReadError, httpx.RemoteProtocolError):
            # The provider can close an idle connection while the next request
            # is on its way. Only that request needs a new connection. After a
            # part of the answer, a second request is a second paid call.
            if not can_send_again:
                raise
            # A separate client, because the provider can close the other idle
            # connections of this one too.
            async with httpx.AsyncClient(timeout=self._timeout_seconds) as client:
                return await client.post(url, **kwargs)

    async def aclose(self) -> None:
        await self._client.aclose()
