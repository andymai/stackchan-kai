from __future__ import annotations

import asyncio
import re
import time
import typing
from collections.abc import AsyncIterator, Callable, Iterator
from pathlib import Path

import httpx
import pytest
from fastapi import FastAPI
from fastapi.routing import APIRoute
from fastapi.testclient import TestClient
from starlette.types import Message, Scope

from stackchan_sidecar.companion import register_companion
from stackchan_sidecar.config import Settings
from stackchan_sidecar.session_status import SessionStatus

from .conftest import TEST_TOKEN

_BEARER = {"Authorization": f"Bearer {TEST_TOKEN}"}
_DAY = 24 * 60 * 60.0


def _settings(**overrides: object) -> Settings:
    base: dict[str, object] = {
        "SIDECAR_BEARER_TOKEN": TEST_TOKEN,
        "ANTHROPIC_API_KEY": "sk-ant-test",
    }
    base.update(overrides)
    return Settings(**base)  # type: ignore[arg-type]


def test_register_companion_noop_when_disabled() -> None:
    app = FastAPI()
    register_companion(app, _settings(SIDECAR_COMPANION_ENABLED=False))
    paths = {r.path for r in app.routes}  # type: ignore[attr-defined]
    assert "/v1/state-proxy" not in paths
    assert "/companion/healthz" not in paths


def test_register_companion_registers_routes_when_enabled() -> None:
    app = FastAPI()
    register_companion(app, _settings())
    paths = {r.path for r in app.routes}  # type: ignore[attr-defined]
    assert "/v1/state-proxy" in paths
    assert "/v1/session-status" in paths
    assert "/v1/firmware-cmd/{name}" in paths
    assert "/v1/companion/session" in paths
    assert "/companion/healthz" in paths


def test_companion_healthz_returns_firmware_url() -> None:
    app = FastAPI()
    register_companion(app, _settings(STACKCHAN_FIRMWARE_URL="http://example.local"))
    with TestClient(app) as c:
        r = c.get("/companion/healthz", headers=_BEARER)
    assert r.status_code == 200
    body = r.json()
    assert body["status"] == "ok"
    assert body["firmware_url"] == "http://example.local"


def _fake_firmware(
    monkeypatch: pytest.MonkeyPatch, *, stream_status: int = 200, stream_body: bytes = b""
) -> list[dict[str, object]]:
    posts: list[dict[str, object]] = []

    class FakeStreamResp:
        status_code = stream_status

        async def aread(self) -> bytes:
            return stream_body

        async def aiter_raw(self) -> AsyncIterator[bytes]:
            yield stream_body

    class FakeStream:
        async def __aenter__(self) -> FakeStreamResp:
            return FakeStreamResp()

        async def __aexit__(self, *_: object) -> None:
            return None

    class FakePostResp:
        status_code = 200
        text = '{"ok":true}'
        headers: typing.ClassVar[dict[str, str]] = {"content-type": "application/json"}

        def json(self) -> dict[str, object]:
            return {"ok": True}

    class FakeClient:
        def __init__(self, *_: object, **__: object) -> None:
            pass

        async def __aenter__(self) -> FakeClient:
            return self

        async def __aexit__(self, *_: object) -> None:
            return None

        def stream(self, *_: object, **__: object) -> FakeStream:
            return FakeStream()

        async def post(self, url: str, json: object, headers: dict[str, str]) -> FakePostResp:
            posts.append({"url": url, "json": json, "headers": headers})
            return FakePostResp()

        async def aclose(self) -> None:
            return None

    monkeypatch.setattr("stackchan_sidecar.companion.httpx.AsyncClient", FakeClient)
    return posts


@pytest.fixture
def companion(monkeypatch: pytest.MonkeyPatch) -> Iterator[TestClient]:
    monkeypatch.setattr("stackchan_sidecar.companion._FAILED_LOGIN_DELAY_SECONDS", 0.0)
    app = FastAPI()
    register_companion(app, _settings(STACKCHAN_FIRMWARE_TOKEN="fw-secret"))
    with TestClient(app) as c:
        yield c


def _login(c: TestClient, token: str = TEST_TOKEN, **headers: str) -> httpx.Response:
    r: httpx.Response = c.post(
        "/v1/companion/session", headers={"Authorization": f"Bearer {token}", **headers}
    )
    return r


def _signed_in_routes() -> list[tuple[str, str]]:
    empty = FastAPI()
    app = FastAPI()
    register_companion(app, _settings())
    builtin = {r.path for r in empty.routes}  # type: ignore[attr-defined]
    routes = [
        (method, route.path.replace("{name}", "listen"))
        for route in app.routes
        if isinstance(route, APIRoute) and route.path not in builtin
        for method in sorted(route.methods)
    ]
    return [r for r in routes if r != ("POST", "/v1/companion/session")]


_COMPANION_ROUTES = _signed_in_routes()


def test_signed_in_routes_are_all_companion_routes() -> None:
    assert _COMPANION_ROUTES == [
        ("GET", "/v1/companion/session"),
        ("GET", "/v1/state-proxy"),
        ("GET", "/v1/session-status"),
        ("POST", "/v1/firmware-cmd/listen"),
        ("GET", "/companion/healthz"),
    ]


@pytest.mark.parametrize(("method", "path"), _COMPANION_ROUTES)
@pytest.mark.parametrize(
    "headers",
    [
        {},
        {"Authorization": "Bearer wrong"},
        {"Authorization": b"Bearer t\xf6ken"},
        {"Cookie": "stackchan_companion=wrong"},
        {"Cookie": "stackchan_companion="},
        {"Cookie": f"stackchan_companion={TEST_TOKEN}"},
    ],
)
def test_companion_route_needs_token_or_session(
    companion: TestClient,
    monkeypatch: pytest.MonkeyPatch,
    method: str,
    path: str,
    headers: dict[str, str | bytes],
) -> None:
    posts = _fake_firmware(monkeypatch)
    r = companion.request(
        method, path, json={} if method == "POST" else None, headers=_encoded(headers)
    )
    assert r.status_code == 401
    assert posts == []


def _encoded(headers: dict[str, str | bytes]) -> dict[bytes, bytes]:
    return {k.encode(): v if isinstance(v, bytes) else v.encode() for k, v in headers.items()}


def test_login_sets_random_strict_cookie() -> None:
    values = []
    for _ in range(2):
        app = FastAPI()
        register_companion(app, _settings())
        with TestClient(app) as c:
            r = _login(c)
        assert r.status_code == 204
        set_cookie = r.headers["set-cookie"]
        assert "HttpOnly" in set_cookie
        assert "SameSite=strict" in set_cookie
        assert "Secure" not in set_cookie
        assert TEST_TOKEN not in set_cookie
        values.append(r.cookies["stackchan_companion"])
    assert values[0] != values[1]
    assert min(len(v) for v in values) >= 32


def test_login_over_https_sets_secure_cookie() -> None:
    app = FastAPI()
    register_companion(app, _settings())
    with TestClient(app, base_url="https://testserver") as c:
        r = _login(c)
    assert "Secure" in r.headers["set-cookie"]


def test_login_from_https_page_behind_http_proxy_sets_secure_cookie(companion: TestClient) -> None:
    r = _login(companion, Origin="https://testserver")
    assert r.status_code == 204
    assert "Secure" in r.headers["set-cookie"]


def test_token_with_inner_spaces_signs_in() -> None:
    app = FastAPI()
    register_companion(app, _settings(SIDECAR_BEARER_TOKEN="correct horse battery"))
    with TestClient(app) as c:
        assert _login(c, token="correct horse battery").status_code == 204


def test_login_with_wrong_token_waits_and_sets_no_cookie(
    companion: TestClient, monkeypatch: pytest.MonkeyPatch
) -> None:
    waits: list[float] = []

    async def fake_sleep(seconds: float) -> None:
        waits.append(seconds)

    monkeypatch.setattr("stackchan_sidecar.companion._FAILED_LOGIN_DELAY_SECONDS", 1.0)
    monkeypatch.setattr("stackchan_sidecar.companion.asyncio.sleep", fake_sleep)
    r = _login(companion, token="wrong")
    assert r.status_code == 401
    assert "set-cookie" not in r.headers
    assert waits == [1.0]
    assert companion.get("/v1/companion/session").status_code == 401


def test_session_cookie_opens_event_stream(
    companion: TestClient, monkeypatch: pytest.MonkeyPatch
) -> None:
    _fake_firmware(monkeypatch, stream_body=b'data: {"emotion":"happy"}\n\n')
    _login(companion)
    assert companion.get("/v1/companion/session").status_code == 204
    r = companion.get("/v1/state-proxy")
    assert r.status_code == 200
    assert r.headers["content-type"].startswith("text/event-stream")
    assert r.content == b'data: {"emotion":"happy"}\n\n'


def test_session_cookie_sends_command_from_the_same_origin(
    companion: TestClient, monkeypatch: pytest.MonkeyPatch
) -> None:
    posts = _fake_firmware(monkeypatch)
    _login(companion, Origin="http://testserver")
    r = companion.post(
        "/v1/firmware-cmd/listen",
        json={"duration_ms": 4000},
        headers={"Origin": "http://testserver"},
    )
    assert r.status_code == 200
    assert [p["url"] for p in posts] == ["http://stackchan.local/listen"]


@pytest.mark.parametrize(
    ("method", "path"), [*_COMPANION_ROUTES, ("POST", "/v1/companion/session")]
)
@pytest.mark.parametrize("origin", ["http://other.example", "http://testserver:3000", "null"])
def test_request_with_other_origin_gets_403(
    companion: TestClient, monkeypatch: pytest.MonkeyPatch, method: str, path: str, origin: str
) -> None:
    posts = _fake_firmware(monkeypatch)
    _login(companion)
    r = companion.request(
        method,
        path,
        json={} if method == "POST" else None,
        headers={**_BEARER, "Origin": origin},
    )
    assert r.status_code == 403
    assert posts == []


@pytest.mark.parametrize(("method", "path"), _COMPANION_ROUTES)
def test_session_belongs_to_the_host_name_of_the_sign_in(
    companion: TestClient, monkeypatch: pytest.MonkeyPatch, method: str, path: str
) -> None:
    posts = _fake_firmware(monkeypatch)
    _login(companion)
    r = companion.request(
        method,
        f"http://other.example:8080{path}",
        json={} if method == "POST" else None,
        headers={"Origin": "http://other.example:8080"},
    )
    assert r.request.headers["host"] == "other.example:8080"
    assert r.status_code == 401
    assert posts == []


@pytest.fixture
def skip_time(monkeypatch: pytest.MonkeyPatch) -> Callable[[float], None]:
    # The event loop reads this clock too, so it must continue to run.
    real = time.monotonic
    offset = 0.0

    def skip(seconds: float) -> None:
        nonlocal offset
        offset += seconds

    monkeypatch.setattr(time, "monotonic", lambda: real() + offset)
    return skip


def _new_session(c: TestClient) -> dict[str, str]:
    value = _login(c).cookies["stackchan_companion"]
    c.cookies.clear()
    return {"Cookie": f"stackchan_companion={value}"}


def test_session_works_until_its_end(
    companion: TestClient, monkeypatch: pytest.MonkeyPatch, skip_time: Callable[[float], None]
) -> None:
    posts = _fake_firmware(monkeypatch)
    session = _new_session(companion)
    skip_time(30 * _DAY - 60)
    assert companion.get("/v1/companion/session", headers=session).status_code == 204
    skip_time(60)
    for method, path in _COMPANION_ROUTES:
        r = companion.request(method, path, json={} if method == "POST" else None, headers=session)
        assert r.status_code == 401
    assert posts == []


def test_each_sign_in_has_its_own_value(companion: TestClient) -> None:
    assert _new_session(companion) != _new_session(companion)


def test_end_of_one_session_keeps_the_other(
    companion: TestClient, skip_time: Callable[[float], None]
) -> None:
    first = _new_session(companion)
    skip_time(_DAY)
    second = _new_session(companion)
    skip_time(29 * _DAY)
    assert companion.get("/v1/companion/session", headers=first).status_code == 401
    assert companion.get("/v1/companion/session", headers=second).status_code == 204


def test_sign_in_at_the_limit_ends_the_oldest_session(companion: TestClient) -> None:
    sessions = [_new_session(companion) for _ in range(65)]
    codes = [companion.get("/v1/companion/session", headers=s).status_code for s in sessions]
    assert codes == [401] + [204] * 64


@pytest.mark.parametrize(
    ("signed_in", "frames"), [(True, b"data: 1\n\n"), (False, b"data: 1\n\ndata: 2\n\n")]
)
def test_state_proxy_stream_ends_with_its_session(
    companion: TestClient,
    monkeypatch: pytest.MonkeyPatch,
    skip_time: Callable[[float], None],
    signed_in: bool,
    frames: bytes,
) -> None:
    def firmware(_: httpx.Request) -> httpx.Response:
        async def body() -> AsyncIterator[bytes]:
            yield b"data: 1\n\n"
            skip_time(30 * _DAY)
            yield b"data: 2\n\n"

        return httpx.Response(200, content=body())

    real_client = httpx.AsyncClient
    monkeypatch.setattr(
        "stackchan_sidecar.companion.httpx.AsyncClient",
        lambda **_: real_client(transport=httpx.MockTransport(firmware)),
    )
    headers = _new_session(companion) if signed_in else _BEARER
    assert companion.get("/v1/state-proxy", headers=headers).content == frames


def test_session_status_stream_ends_with_its_session(skip_time: Callable[[float], None]) -> None:
    class Status(SessionStatus):
        changes = 0

        async def changed(self) -> None:
            self.changes += 1
            assert self.changes == 1, "the stream continues after the end of the session"
            skip_time(30 * _DAY)

    app = _app_with_status(Status())
    with TestClient(app) as c:
        r = c.get("/v1/session-status", headers=_new_session(c))
    assert r.status_code == 200
    assert r.content.count(b"\n\n") == 1


def test_session_cookie_name_has_the_port_of_the_sidecar() -> None:
    app = FastAPI()
    register_companion(app, _settings())
    with (
        TestClient(app, base_url="http://robot.example:8080") as c,
        TestClient(app, base_url="http://robot.example") as default_port,
    ):
        assert list(_login(c).cookies) == ["stackchan_companion_8080"]
        assert c.get("/v1/companion/session").status_code == 204
        assert list(_login(default_port).cookies) == ["stackchan_companion"]


@pytest.mark.parametrize(
    ("site", "code"), [("same-origin", 204), ("none", 204), ("same-site", 403), ("cross-site", 403)]
)
def test_request_must_be_same_origin_for_the_browser(
    companion: TestClient, site: str, code: int
) -> None:
    headers = {"Origin": "http://testserver", "Sec-Fetch-Site": site}
    assert _login(companion, **headers).status_code == code
    r = companion.get("/v1/companion/session", headers={**_BEARER, **headers})
    assert r.status_code == code


def test_state_proxy_relays_upstream_error_envelope(monkeypatch: pytest.MonkeyPatch) -> None:
    # If the firmware refuses, the sidecar must surface a parseable SSE error
    # frame rather than tearing down the operator's connection silently.
    _fake_firmware(monkeypatch, stream_status=503, stream_body=b"upstream offline")
    app = FastAPI()
    register_companion(app, _settings())
    with TestClient(app) as c:
        r = c.get("/v1/state-proxy", headers=_BEARER)
    assert r.status_code == 200
    assert r.headers["content-type"].startswith("text/event-stream")
    assert b"event: error" in r.content
    assert b"upstream 503" in r.content


def test_register_companion_skips_static_mount_when_dist_missing(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    monkeypatch.setattr("stackchan_sidecar.companion._resolve_static_dir", lambda: None)
    app = FastAPI()
    register_companion(app, _settings())
    # SSE route still registers regardless of bundle presence.
    paths = {r.path for r in app.routes}  # type: ignore[attr-defined]
    assert "/v1/state-proxy" in paths
    # No StaticFiles mount under /companion.
    mounts = [r for r in app.routes if getattr(r, "name", None) == "companion"]
    assert mounts == []


def test_register_companion_mounts_static_when_dist_exists(
    monkeypatch: pytest.MonkeyPatch, tmp_path: Path
) -> None:
    fake_dist = tmp_path / "web" / "dist"
    fake_dist.mkdir(parents=True)
    (fake_dist / "index.html").write_text("<html><body>companion</body></html>", encoding="utf-8")
    monkeypatch.setattr("stackchan_sidecar.companion._resolve_static_dir", lambda: fake_dist)

    app = FastAPI()
    register_companion(app, _settings())
    with TestClient(app) as c:
        r = c.get("/companion/")
    assert r.status_code == 200
    assert "companion" in r.text


def _app_with_status(status: SessionStatus, **settings_overrides: object) -> FastAPI:
    app = FastAPI()
    app.state.session_status = status
    register_companion(app, _settings(**settings_overrides))
    return app


def test_session_status_sse_route_resolves_against_app_state() -> None:
    # Direct streaming-body assertions hang under httpx's ASGI transport
    # (it doesn't propagate http.disconnect to request.is_disconnected(),
    # so the keepalive loop never exits). The SessionStatus state machine
    # and `_format_status` are exercised by test_session_status.py; here
    # we just confirm the route reads `app.state.session_status` and 503s
    # cleanly when it's absent.
    app = FastAPI()
    register_companion(app, _settings())
    with TestClient(app) as c:
        r = c.get("/v1/session-status", headers=_BEARER)
    # No app.state.session_status configured → 503, no hang.
    assert r.status_code == 503

    # With state wired the route reports text/event-stream on first byte.
    # We can't safely consume the body in TestClient, so just check the
    # response object's media_type via a HEAD-style probe is impossible;
    # the route-registered assertion above covers the wire-up.


async def test_session_status_stream_sends_change_made_between_reads() -> None:
    status = SessionStatus()
    app = _app_with_status(status)
    with TestClient(app) as c:
        session = _new_session(c)
    page_closed = asyncio.Event()
    # Each step runs while the stream waits for the page to take a frame.
    steps: list[Callable[[], None]] = [
        lambda: status.mark_thinking(request_id="r1", session_id="s1"),
        lambda: status.mark_failed(request_id="r1", session_id="s1", error="stt_failed"),
        page_closed.set,
    ]
    codes: list[int] = []
    frames: list[bytes] = []

    async def receive() -> Message:
        await page_closed.wait()
        return {"type": "http.disconnect"}

    async def send(message: Message) -> None:
        if message["type"] == "http.response.start":
            codes.append(message["status"])
        elif message["body"]:
            frames.append(message["body"])
            steps.pop(0)()

    scope: Scope = {
        "type": "http",
        "method": "GET",
        "path": "/v1/session-status",
        "query_string": b"",
        "headers": [(b"host", b"testserver"), (b"cookie", session["Cookie"].encode())],
    }
    await app(scope, receive, send)
    assert codes == [200]
    states = re.findall(rb'"state":"(\w+)"', b"".join(frames))
    assert states == [b"idle", b"thinking", b"idle"]


def test_firmware_cmd_unknown_name_404s() -> None:
    status = SessionStatus()
    app = _app_with_status(status)
    with TestClient(app) as c:
        r = c.post("/v1/firmware-cmd/unknown", json={}, headers=_BEARER)
    assert r.status_code == 404


@pytest.mark.parametrize("name", ["listen", "emotion"])
def test_firmware_cmd_keeps_a_204_empty(monkeypatch: pytest.MonkeyPatch, name: str) -> None:
    async def post(*_: object, **__: object) -> httpx.Response:
        return httpx.Response(204)

    monkeypatch.setattr("stackchan_sidecar.companion.httpx.AsyncClient.post", post)
    with TestClient(_app_with_status(SessionStatus())) as c:
        r = c.post(f"/v1/firmware-cmd/{name}", json={}, headers=_BEARER)
    assert r.status_code == 204
    assert r.content == b""


def test_firmware_cmd_forwards_body_and_bearer(monkeypatch: pytest.MonkeyPatch) -> None:
    posts = _fake_firmware(monkeypatch)
    status = SessionStatus()
    app = _app_with_status(
        status,
        STACKCHAN_FIRMWARE_URL="http://stackchan.example",
        STACKCHAN_FIRMWARE_TOKEN="fw-secret",
    )
    with TestClient(app) as c:
        r = c.post(
            "/v1/firmware-cmd/emotion",
            json={"emotion": "happy", "hold_ms": 30000},
            headers=_BEARER,
        )
    assert r.status_code == 200
    assert r.json() == {"ok": True}
    assert posts == [
        {
            "url": "http://stackchan.example/emotion",
            "json": {"emotion": "happy", "hold_ms": 30000},
            "headers": {
                "Content-Type": "application/json",
                "Authorization": "Bearer fw-secret",
            },
        }
    ]


@pytest.mark.parametrize(
    ("status_code", "reason"),
    [
        (400, "the robot refused the values of the command"),
        (401, "the robot refused the token in STACKCHAN_FIRMWARE_TOKEN"),
        (404, "the firmware of the robot does not have this command"),
        (500, "the robot answered with an error"),
    ],
)
@pytest.mark.parametrize("content_type", ["application/json", "text/html"])
def test_firmware_cmd_error_has_a_fixed_reason(
    monkeypatch: pytest.MonkeyPatch, status_code: int, reason: str, content_type: str
) -> None:
    def firmware(request: httpx.Request) -> httpx.Response:
        error = {"request": dict(request.headers), "file": "/home/robot/.env", "key": "sk-ant-test"}
        return httpx.Response(status_code, json=error, headers={"Content-Type": content_type})

    real_client = httpx.AsyncClient
    monkeypatch.setattr(
        "stackchan_sidecar.companion.httpx.AsyncClient",
        lambda **_: real_client(transport=httpx.MockTransport(firmware)),
    )
    app = _app_with_status(SessionStatus(), STACKCHAN_FIRMWARE_TOKEN="fw-secret")
    with TestClient(app) as c:
        r = c.post("/v1/firmware-cmd/listen", json={}, headers=_BEARER)
    assert r.status_code == status_code
    assert r.json() == {"detail": reason}


def test_firmware_cmd_502_when_firmware_unreachable(monkeypatch: pytest.MonkeyPatch) -> None:
    class FakeClient:
        def __init__(self, *_: object, **__: object) -> None:
            pass

        async def __aenter__(self) -> FakeClient:
            return self

        async def __aexit__(self, *_: object) -> None:
            return None

        async def post(self, *_: object, **__: object) -> None:
            raise httpx.ConnectError("no route for fw-secret")

    monkeypatch.setattr("stackchan_sidecar.companion.httpx.AsyncClient", FakeClient)

    status = SessionStatus()
    app = _app_with_status(status)
    with TestClient(app) as c:
        r = c.post("/v1/firmware-cmd/listen", json={"duration_ms": 4000}, headers=_BEARER)
    assert r.status_code == 502
    assert r.json() == {"detail": "firmware unreachable"}
