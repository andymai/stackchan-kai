"""The cloud providers against a local server that holds its connections open."""

import asyncio
import json
from collections import deque
from collections.abc import AsyncIterator, Awaitable, Callable

import httpx
import pytest

from stackchan_sidecar.app import create_app
from stackchan_sidecar.config import Settings
from stackchan_sidecar.stt.deepgram import DeepgramSTT
from stackchan_sidecar.tts import ElevenLabsProvider, TTSError

from .conftest import FakeLLM

_TIMEOUT_SECONDS = 1.0


class ProviderServer:
    """Repeats the word of each request. `plan` has the exceptions, one per request."""

    def __init__(self) -> None:
        self.url = ""
        self.plan: deque[str] = deque()
        self.send_late_answers = asyncio.Event()
        self.drops_used_connections = False
        self.requests = 0
        self.connections = 0
        self.open_connections = 0

    async def handle(self, reader: asyncio.StreamReader, writer: asyncio.StreamWriter) -> None:
        self.connections += 1
        self.open_connections += 1
        try:
            is_used = False
            while await self._answer(reader, writer, is_used):
                is_used = True
        except (asyncio.IncompleteReadError, ConnectionError):
            pass
        finally:
            self.open_connections -= 1
            writer.close()

    async def _answer(
        self, reader: asyncio.StreamReader, writer: asyncio.StreamWriter, is_used: bool
    ) -> bool:
        head = (await reader.readuntil(b"\r\n\r\n")).lower()
        length = int(head.partition(b"content-length:")[2].split(b"\r\n")[0])
        sent = await reader.readexactly(length)
        self.requests += 1
        step = self.plan.popleft() if self.plan else "answer"
        if step == "drop" or (is_used and self.drops_used_connections):
            return False
        if step == "late":
            await self.send_late_answers.wait()
        if sent.startswith(b"{"):
            answer = json.loads(sent)["text"].encode()
        else:
            alternatives = [{"transcript": sent.decode()}]
            answer = json.dumps(
                {"results": {"channels": [{"alternatives": alternatives}]}}
            ).encode()
        status = b"401 Unauthorized" if step == "wrong key" else b"200 OK"
        size = len(answer) + 1 if step == "cut off" else len(answer)
        writer.write(b"HTTP/1.1 %b\r\nContent-Length: %d\r\n\r\n%b" % (status, size, answer))
        await writer.drain()
        return step not in ("answer, then close", "cut off")


@pytest.fixture
async def server(monkeypatch: pytest.MonkeyPatch) -> AsyncIterator[ProviderServer]:
    state = ProviderServer()
    listener = await asyncio.start_server(state.handle, "127.0.0.1", 0)
    state.url = f"http://127.0.0.1:{listener.sockets[0].getsockname()[1]}/"
    monkeypatch.setattr("stackchan_sidecar.stt.deepgram._ENDPOINT", state.url)
    monkeypatch.setattr("stackchan_sidecar.tts.elevenlabs._ENDPOINT_TEMPLATE", state.url)
    yield state
    listener.close()


def _deepgram() -> DeepgramSTT:
    return DeepgramSTT(api_key="dg-test", timeout_seconds=_TIMEOUT_SECONDS)


def _elevenlabs() -> ElevenLabsProvider:
    return ElevenLabsProvider(api_key="sk-test", voice_id="V1", timeout_seconds=_TIMEOUT_SECONDS)


type Ask = Callable[[str], Awaitable[str]]


@pytest.fixture(params=["deepgram", "elevenlabs"])
def ask(request: pytest.FixtureRequest) -> Ask:
    if request.param == "deepgram":
        stt = _deepgram()
        return lambda word: stt.transcribe(word.encode())
    tts = _elevenlabs()

    async def speak(word: str) -> str:
        return (await tts.synthesize(word)).pcm.decode()

    return speak


async def test_calls_share_one_connection(server: ProviderServer, ask: Ask) -> None:
    assert [await ask("left"), await ask("down")] == ["left", "down"]
    assert server.connections == 1


async def test_calls_at_the_same_time_get_their_own_answers(
    server: ProviderServer, ask: Ask
) -> None:
    words = ["left", "down", "back", "to"] * 5
    for _ in range(3):
        assert await asyncio.gather(*map(ask, words)) == words


@pytest.mark.parametrize("step", ["answer, then close", "wrong key"])
async def test_call_works_after_the_provider_ends_the_last_one(
    server: ProviderServer, ask: Ask, step: str
) -> None:
    server.plan.append(step)
    if step == "wrong key":
        with pytest.raises((httpx.HTTPStatusError, TTSError), match="401"):
            await ask("left")
    else:
        assert await ask("left") == "left"
    assert await ask("down") == "down"


@pytest.mark.parametrize("idle_connections", [1, 3])
async def test_call_works_when_the_provider_closes_idle_connections_late(
    server: ProviderServer, ask: Ask, idle_connections: int
) -> None:
    await asyncio.gather(*[ask("left") for _ in range(idle_connections)])
    server.drops_used_connections = True
    assert await ask("down") == "down"


async def test_failure_on_a_new_connection_is_not_sent_again(
    server: ProviderServer, ask: Ask
) -> None:
    server.plan.append("drop")
    with pytest.raises((httpx.RemoteProtocolError, TTSError)):
        await ask("left")
    assert server.requests == 1


async def test_call_is_not_sent_again_after_a_part_of_the_answer(
    server: ProviderServer, ask: Ask
) -> None:
    server.plan.extend(["answer", "cut off"])
    assert await ask("left") == "left"
    with pytest.raises((httpx.RemoteProtocolError, TTSError)):
        await ask("down")
    assert server.requests == 2


@pytest.mark.parametrize("limit", [0.1, 2 * _TIMEOUT_SECONDS])
async def test_call_after_a_timeout_does_not_get_the_late_answer(
    server: ProviderServer, ask: Ask, limit: float
) -> None:
    assert await ask("back") == "back"
    server.plan.append("late")
    with pytest.raises((TimeoutError, httpx.ReadTimeout, TTSError)):
        await asyncio.wait_for(ask("left"), timeout=limit)
    assert await ask("down") == "down"
    server.send_late_answers.set()
    assert await ask("to") == "to"


async def test_connections_close_when_the_sidecar_stops(
    server: ProviderServer, settings: Settings
) -> None:
    stt, tts = _deepgram(), _elevenlabs()
    app = create_app(settings, stt, FakeLLM(), tts=tts)
    async with app.router.lifespan_context(app):
        await stt.transcribe(b"left")
        await tts.synthesize("left")
        assert server.open_connections == 2
    async with asyncio.timeout(1):
        while server.open_connections:
            await asyncio.sleep(0.01)
