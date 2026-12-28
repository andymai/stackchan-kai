"""Companion endpoints: a static 3D mirror app + relays to the firmware.

Mounted under `/companion/` (the bundled webapp). Three relay routes give
the companion everything it needs, so the browser only talks to the
sidecar:

- `GET /v1/state-proxy` — SSE relay of the firmware's `/state/stream`.
- `GET /v1/session-status` — SSE stream of the voice agent's state
  machine (`idle` / `thinking`) plus the last completed turn.
- `POST /v1/firmware-cmd/{listen,emotion}` — allow-listed proxies that
  inject the firmware bearer (held by the sidecar, not the browser)
  before forwarding.

Only the static bundle is open. The other routes need the sidecar bearer
token or the session cookie, because `EventSource` cannot send an
`Authorization` header. `POST /v1/companion/session` exchanges the token
for the cookie.
"""

from __future__ import annotations

import asyncio
import json
import logging
import re
from collections.abc import AsyncGenerator, AsyncIterator
from contextlib import aclosing, suppress
from pathlib import Path
from typing import Any

import httpx
from fastapi import APIRouter, Depends, FastAPI, Header, HTTPException, Request
from fastapi.responses import JSONResponse, Response, StreamingResponse
from fastapi.staticfiles import StaticFiles

from .auth import make_verifier
from .companion_sessions import CompanionSessions
from .config import Settings
from .session_status import SessionStatus, Snapshot, snapshot_to_dict

_LOG = logging.getLogger("stackchan_sidecar.companion")

_UPSTREAM_TIMEOUT = httpx.Timeout(connect=5.0, read=None, write=5.0, pool=5.0)
_CMD_TIMEOUT = httpx.Timeout(connect=3.0, read=5.0, write=3.0, pool=3.0)

# Allow-listed firmware POST endpoints reachable via /v1/firmware-cmd/.
# Anything outside this map 404s — the proxy is intentionally not a
# generic relay so a hostile browser can't pivot through it.
_FIRMWARE_CMD_PATHS: dict[str, str] = {
    "listen": "/listen",
    "emotion": "/emotion",
}

_REFUSED_TOKEN = "the robot refused the token in STACKCHAN_FIRMWARE_TOKEN"
_FIRMWARE_ERRORS: dict[int, str] = {
    400: "the robot refused the values of the command",
    401: _REFUSED_TOKEN,
    403: _REFUSED_TOKEN,
    404: "the firmware of the robot does not have this command",
}

_SESSION_COOKIE = "stackchan_companion"
_SESSION_MAX_AGE_SECONDS = 30 * 24 * 60 * 60
_FAILED_LOGIN_DELAY_SECONDS = 1.0


def _resolve_static_dir() -> Path | None:
    # sidecar/src/stackchan_sidecar/companion.py -> sidecar/web/dist
    here = Path(__file__).resolve()
    candidate = here.parents[2] / "web" / "dist"
    if candidate.is_dir() and (candidate / "index.html").is_file():
        return candidate
    return None


def _require_same_origin(request: Request) -> None:
    # SameSite does not separate two ports of one host, so compare the
    # origin too. Clients that are not browsers send no Origin.
    origin = request.headers.get("origin")
    same_host = origin is None or origin.partition("://")[2] == request.headers.get("host")
    # The scheme of the request is not reliable behind an HTTPS proxy, and
    # Host has no port for http://h and for https://h. The browser compares
    # the full origin and reports the result here.
    same_origin = request.headers.get("sec-fetch-site", "none") in ("same-origin", "none")
    if not (same_host and same_origin):
        raise HTTPException(status_code=403, detail="cross-origin request refused")


def _session_cookie_name(request: Request) -> str:
    # Browsers share cookies between the ports of a host name. With the port
    # in the name, two sidecars on one host do not replace each other's cookie.
    port = re.search(r":(\d+)$", request.headers.get("host", ""))
    return f"{_SESSION_COOKIE}_{port[1]}" if port else _SESSION_COOKIE


def register_companion(app: FastAPI, settings: Settings) -> None:
    """Wire companion routes into an existing FastAPI app.

    Idempotent and side-effect-light: if the static bundle is missing the
    mount is skipped and a single warning is logged. The relay routes
    register regardless so the sidecar process is still useful when only
    the firmware bundle is rebuilt.
    """
    if not settings.companion_enabled:
        _LOG.info("companion disabled via SIDECAR_COMPANION_ENABLED=false")
        return

    verify_bearer = make_verifier(settings.bearer_token)
    sessions = CompanionSessions(max_age_seconds=_SESSION_MAX_AGE_SECONDS)

    # Async, because FastAPI runs a sync dependency in a worker thread, and
    # `sessions` has no lock.
    async def require_session(request: Request, authorization: str = Header(default="")) -> None:
        cookie = request.cookies.get(_session_cookie_name(request), "")
        if sessions.is_open(cookie):
            request.state.companion_session = cookie
        else:
            verify_bearer(request, authorization)

    async def until_session_ends(
        request: Request, frames: AsyncGenerator[bytes]
    ) -> AsyncIterator[bytes]:
        # A caller with the bearer token has no session, so no end.
        session: str | None = getattr(request.state, "companion_session", None)
        async with aclosing(frames):
            async for frame in frames:
                if session is not None and not sessions.is_open(session):
                    return
                yield frame

    login_router = APIRouter(dependencies=[Depends(_require_same_origin)])
    router = APIRouter(dependencies=[Depends(_require_same_origin), Depends(require_session)])

    @login_router.post("/v1/companion/session")
    async def log_in(request: Request, authorization: str = Header(default="")) -> Response:
        try:
            verify_bearer(request, authorization)
        except HTTPException:
            await asyncio.sleep(_FAILED_LOGIN_DELAY_SECONDS)
            raise
        # Uvicorn reports `http` behind an HTTPS proxy that it does not
        # trust, but the browser sends the scheme of the page in Origin.
        page_is_https = request.headers.get("origin", "").startswith("https://")
        response = Response(status_code=204)
        response.set_cookie(
            _session_cookie_name(request),
            sessions.open(),
            max_age=_SESSION_MAX_AGE_SECONDS,
            httponly=True,
            samesite="strict",
            secure=page_is_https or request.url.scheme == "https",
        )
        return response

    @router.get("/v1/companion/session")
    async def check_session() -> Response:
        return Response(status_code=204)

    @router.get("/v1/state-proxy")
    async def state_proxy(request: Request) -> StreamingResponse:
        upstream = settings.firmware_url.rstrip("/") + "/state/stream"
        headers = {"Accept": "text/event-stream"}
        if settings.firmware_token:
            headers["Authorization"] = f"Bearer {settings.firmware_token}"

        client = httpx.AsyncClient(timeout=_UPSTREAM_TIMEOUT)

        async def stream() -> AsyncGenerator[bytes]:
            try:
                async with client.stream("GET", upstream, headers=headers) as resp:
                    if resp.status_code != 200:
                        text = await resp.aread()
                        _LOG.warning(
                            "state-proxy upstream %s returned %s: %s",
                            upstream,
                            resp.status_code,
                            text[:200],
                        )
                        yield (
                            b"event: error\ndata: upstream "
                            + str(resp.status_code).encode()
                            + b"\n\n"
                        )
                        return
                    async for chunk in resp.aiter_raw():
                        if await request.is_disconnected():
                            break
                        if chunk:
                            yield chunk
            except httpx.HTTPError as e:
                _LOG.warning("state-proxy transport error: %s", e)
                yield b"event: error\ndata: transport\n\n"
            finally:
                await client.aclose()

        return StreamingResponse(
            until_session_ends(request, stream()),
            media_type="text/event-stream",
            headers={"Cache-Control": "no-store", "X-Accel-Buffering": "no"},
        )

    @router.get("/v1/session-status")
    async def session_status_stream(request: Request) -> StreamingResponse:
        status: SessionStatus | None = getattr(request.app.state, "session_status", None)
        if status is None:
            raise HTTPException(status_code=503, detail="session-status not initialised")
        # Optional `?session_id=<id>` filter: subscribers in a
        # multi-unit deployment can pin to one device's view. When
        # absent the stream emits the most-recently-updated session,
        # matching the single-unit shape the companion app was
        # built for.
        session_id = request.query_params.get("session_id")

        async def stream() -> AsyncGenerator[bytes]:
            sent: Snapshot | None = None
            while not await request.is_disconnected():
                # `changed()` only reports transitions that occur during
                # the wait, so compare with the last sent snapshot first.
                current = status.get(session_id)
                if current is not sent:
                    sent = current
                    yield _format_status(current)
                    continue
                with suppress(TimeoutError):
                    await asyncio.wait_for(status.changed(), timeout=2.0)
                # `until_session_ends` looks at the sign-in once per frame, so a
                # change of a different robot must send a frame too.
                if status.get(session_id) is sent:
                    yield b": keepalive\n\n"

        return StreamingResponse(
            until_session_ends(request, stream()),
            media_type="text/event-stream",
            headers={"Cache-Control": "no-store", "X-Accel-Buffering": "no"},
        )

    @router.post("/v1/firmware-cmd/{name}")
    async def firmware_cmd(name: str, request: Request) -> Response:
        upstream_path = _FIRMWARE_CMD_PATHS.get(name)
        if upstream_path is None:
            raise HTTPException(status_code=404, detail=f"unknown firmware command: {name}")

        upstream = settings.firmware_url.rstrip("/") + upstream_path
        try:
            body = await request.json()
        except json.JSONDecodeError:
            raise HTTPException(status_code=400, detail="body must be JSON") from None

        headers = {"Content-Type": "application/json"}
        if settings.firmware_token:
            headers["Authorization"] = f"Bearer {settings.firmware_token}"

        try:
            async with httpx.AsyncClient(timeout=_CMD_TIMEOUT) as client:
                resp = await client.post(upstream, json=body, headers=headers)
        except httpx.HTTPError as e:
            _LOG.warning("firmware-cmd %s transport error: %s", name, e)
            raise HTTPException(status_code=502, detail="firmware unreachable") from None

        if resp.status_code >= 400:
            _LOG.info("firmware-cmd %s returned %s: %s", name, resp.status_code, resp.text[:200])
            # The browser shows this text, so it has no part of the answer of
            # the robot. That answer is in the log.
            raise HTTPException(
                status_code=resp.status_code,
                detail=_FIRMWARE_ERRORS.get(resp.status_code, "the robot answered with an error"),
            )

        if resp.status_code == 204:
            return Response(status_code=204)

        ct = resp.headers.get("content-type", "")
        payload: Any
        if ct.startswith("application/json"):
            try:
                payload = resp.json()
            except json.JSONDecodeError:
                payload = {"raw": resp.text}
        else:
            payload = {"raw": resp.text}
        return JSONResponse(payload, status_code=resp.status_code)

    @router.get("/companion/healthz")
    async def companion_healthz() -> dict[str, object]:
        return {"status": "ok", "firmware_url": settings.firmware_url}

    app.include_router(login_router)
    app.include_router(router)

    static_dir = _resolve_static_dir()
    if static_dir is None:
        _LOG.warning(
            "companion static bundle not found; run `just sidecar-companion-build` to build "
            "sidecar/web/. The /v1/state-proxy SSE relay is still active."
        )
        return

    app.mount("/companion", StaticFiles(directory=static_dir, html=True), name="companion")
    _LOG.info("companion mounted: static=%s upstream=%s", static_dir, settings.firmware_url)


def _format_status(snapshot: object) -> bytes:
    # `SessionStatus.get()` returns a frozen dataclass; reuse the
    # helper so the wire shape stays the test-asserted one.
    payload = snapshot_to_dict(snapshot) if isinstance(snapshot, Snapshot) else {}
    return b"data: " + json.dumps(payload, separators=(",", ":")).encode() + b"\n\n"
