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
        self._client = httpx.AsyncClient(
            timeout=timeout_seconds,
            limits=httpx.Limits(
                max_keepalive_connections=_MAX_IDLE_CONNECTIONS,
                keepalive_expiry=_KEEPALIVE_SECONDS,
            ),
        )

    async def post(self, url: str, **kwargs: Any) -> httpx.Response:
        is_new_connection = False

        async def trace(event: str, _info: object) -> None:
            nonlocal is_new_connection
            if event.endswith("connect_tcp.started"):
                is_new_connection = True

        try:
            return await self._client.post(url, extensions={"trace": trace}, **kwargs)
        except (httpx.ReadError, httpx.RemoteProtocolError):
            if is_new_connection:
                raise
            # The provider can close an idle connection while the next request
            # is on its way. That request needs a new connection.
            return await self._client.post(url, **kwargs)

    async def aclose(self) -> None:
        await self._client.aclose()
