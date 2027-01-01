# stackchan-sidecar

Python voice agent sidecar that the stackchan-kai firmware POSTs raw PCM to.
It runs STT (faster-whisper), routes the transcript through an LLM (Anthropic
Claude by default), and returns a short reply for the avatar's toast band plus
an emotion enum for the face.

## Wire contract

The firmware POSTs `audio/L16;rate=16000;channels=1` little-endian s16 PCM
(up to 30 s) to a configurable path; this sidecar serves it on
`POST /v1/listen`. Each request carries:

- `Authorization: Bearer <token>` — when the firmware operator has set
  `agent_sidecar_token`. The sidecar requires a token (`SIDECAR_BEARER_TOKEN`)
  and rejects unauthenticated requests with `401`.
- `X-Session-Id: <uuidv4>` — always present, persisted per device. The sidecar
  reads it for logging today and will use it for per-session memory later.

Response is JSON:

```json
{"text": "hi friend!", "emotion": "happy"}
```

`text` is shown on a 32-character toast band, so the sidecar clamps it
defensively. `emotion` is one of `neutral`, `happy`, `sleepy`, `surprised`,
`sad`, `angry`. Unknown values fall back to `neutral`.

On a graceful failure (provider timeout, transient error exhausted retries,
LLM tool-use parse failure, empty transcript) the sidecar still returns
200 with the same envelope plus an `error` member, so the firmware lands a
meaningful toast:

```json
{
  "text": "thinking too hard, try again",
  "emotion": "sad",
  "error": {"code": "llm_timeout", "stage": "llm"}
}
```

Operator-side validation failures (bad `Content-Type`, wrong sample rate,
too-small or oversize body) still return 4xx with the same envelope shape;
the firmware drops non-2xx replies, so those are for logs and curl smoke
tests. See `errors.py` for the full `code` / `stage` catalog.

The firmware-side schema and request layout live in `docs/sidecar.md` in the
stackchan-kai firmware repo.

## Setup

You need [`uv`](https://docs.astral.sh/uv/) and Python 3.12 or newer.

```bash
cd sidecar/
uv sync
cp .env.example .env
# edit .env: set SIDECAR_BEARER_TOKEN and ANTHROPIC_API_KEY
```

The sidecar reads its settings from `.env` and from environment variables, one
`name=value` per line. `config.example.toml` lists the common settings with
their defaults, but the sidecar does not read a TOML file.

## Run

```bash
uv run stackchan-sidecar
```

or equivalently:

```bash
uv run python -m stackchan_sidecar
```

The first run downloads the `base.en` faster-whisper weights into the default
HuggingFace cache (`~/.cache/huggingface`).

## Smoke test

With the sidecar running on `localhost:8080`:

```bash
curl -s http://localhost:8080/healthz | jq

# Synthesize one second of silence and POST it. Replace TOKEN with whatever
# you set in .env.
TOKEN="$(grep ^SIDECAR_BEARER_TOKEN .env | cut -d= -f2-)"
head -c 32000 /dev/zero | curl -s \
  -H "Authorization: Bearer $TOKEN" \
  -H "Content-Type: audio/L16;rate=16000;channels=1" \
  -H "X-Session-Id: 00000000-0000-4000-8000-000000000000" \
  --data-binary @- \
  http://localhost:8080/v1/listen | jq
```

The request sends silence. The default provider, `faster_whisper`, gives an
empty transcript for it, so the reply has the error code `no_speech` and the LLM
gets no call. POST a recording of a voice to test the LLM too. With `openai` or
`deepgram`, the LLM gets a call when the service returns words for silence.

## Personas

Each `personas/<name>.md` is the full system prompt for that persona. Pick one
in `.env`:

```sh
persona=stack-chan
```

A persona file may carry an optional YAML frontmatter block (between `---`
lines at the start of the file) — the sidecar strips it before sending the
prompt to the model, so you can keep metadata next to the prompt without
polluting it.

### Per-request persona dispatch

Multiple personas on one sidecar: the firmware (or any client) can pick which
one to load per request via the `X-Persona-Name` header. Omitting the header
falls back to the `persona` setting, so single-persona installs work
without changes.

Failure modes the caller sees on `POST /v1/listen`:

| Caller state | Response |
|---|---|
| `X-Persona-Name` is well-formed and the slug is deployed | success |
| `X-Persona-Name` is well-formed but the slug isn't deployed | `404 persona_missing` |
| `X-Persona-Name` is malformed (path traversal, controls, > 64 bytes) | `400 persona_name_invalid` |
| no `X-Persona-Name` and the `persona` setting isn't deployed | `500 persona_missing` |

Discover what's available without grepping the filesystem:

```bash
curl -s http://localhost:8080/v1/personas | jq
{
  "default": "stack-chan",
  "default_deployed": true,
  "personas": ["desk-buddy", "stack-chan"]
}
```

`default_deployed: false` flags a misconfigured install upfront — the next
no-header request would otherwise 500 on first audio POST.

Conversation memory is partitioned per `(session_id, persona)`. A device
switching personas under the same session_id gets a clean slate for the
new voice; the old voice's turns stay addressable under their own bucket
until the TTL sweep.

## Companion page

The sidecar serves a 3D mirror of the robot at `/companion/`. The page shows
the live state and the last turn, and it can open the microphone or set an
emotion. Build it once, then open `http://localhost:8080/companion/`:

```bash
just sidecar-companion-build
```

The Docker image does not contain the page.

The page asks for the value of `SIDECAR_BEARER_TOKEN` and exchanges it for a
session cookie. The sidecar ends a session after 30 days, and a restart ends
all sessions. Then the page asks for the token again. The sidecar keeps 64
sessions at most, and one more sign-in ends the oldest one. A wrong token gets
its reply after one second.

These routes need the session cookie or the `Authorization: Bearer <token>`
header, and they answer `401` without one:

| Route | Function |
|---|---|
| `GET /v1/state-proxy` | relays the state stream of the firmware |
| `GET /v1/session-status` | streams the agent state and the last turn |
| `POST /v1/firmware-cmd/{listen,emotion}` | sends a command with the firmware token |
| `GET /v1/companion/session` | answers `204` when the session is valid |
| `GET /companion/healthz` | shows the firmware URL |

`POST /v1/companion/session` takes the bearer token and sets the cookie. A
request from a page of a different origin gets `403`. A reverse proxy in front
of the sidecar must send the original `Host` header, or each `POST` from the
page gets `403` too.

When the robot refuses a command, the browser console shows the status and a
short reason. The first 200 characters of the answer of the robot are in the
sidecar log.

A browser sends a cookie to each port of a host name. Run the sidecar on a host
name whose other services you trust.

The sidecar speaks plain HTTP. Put an HTTPS proxy in front of it on a network
that you do not trust.

Set `SIDECAR_COMPANION_ENABLED=false` to turn off the page and these routes.

## Provider selection

Pick STT and LLM backends in `.env` (or env vars). Each provider has
its own credential requirement.

`stt_provider` — one of:

- `faster_whisper` (default) — local CPU inference, no key required.
- `openai` — OpenAI Whisper API. Requires `OPENAI_API_KEY`.
- `deepgram` — Deepgram hosted STT. Requires `DEEPGRAM_API_KEY`.

`llm_provider` — one of:

- `anthropic` (default) — Claude via the Anthropic SDK. Requires `ANTHROPIC_API_KEY`.
- `openai` — OpenAI chat completions with tool-use. Requires `OPENAI_API_KEY`.
- `ollama` — local Ollama server. No key; uses `ollama_host` (default
  `http://localhost:11434`). The model is instructed via system prompt to emit
  a JSON object `{"short", "full", "emotion"}` rather than relying on tool-use,
  which is still uneven across local models.

`stt_model` and `llm_model` apply to whichever provider is selected. Leave them
unset to use the default model of that provider:

| Provider | Default model |
|---|---|
| `stt_provider = "faster_whisper"` | `base.en` |
| `stt_provider = "openai"` | `whisper-1` |
| `stt_provider = "deepgram"` | `nova-2` |
| `llm_provider = "anthropic"` | `claude-haiku-4-5` |
| `llm_provider = "openai"` | `gpt-4o-mini` |
| `llm_provider = "ollama"` | `llama3.2:3b` |

`stt_language` is the language that you speak to the robot, as a Whisper
language code such as `ja` (default `en`). Most of these codes are ISO 639-1
codes, but Javanese is `jw` and not `jv`. The setting applies to each STT
provider. The sidecar does not start with an unknown code.

- `faster_whisper`: the default model `base.en` knows only English. For a
  different language, set `stt_model` too, for example to `base`. Cantonese
  (`yue`) needs a newer model, for example `large-v3`. The `distil-large`
  models know only English. In a folder of your own, the sidecar cannot see
  this for a `distil-large` model, so use one only with `en`.
- `deepgram`: the language tags of the Deepgram documentation work too, such as
  `pt-BR`, or `multi` for the multilingual mode.

The sidecar cannot know at the start if OpenAI or Deepgram knows the language.
If the service refuses it, the reply has the error code `stt_failed`.

The language of the reply comes from the persona and from the TTS voice.

## Resilience

Each upstream call (STT, LLM) runs under a per-stage `asyncio.wait_for`
timeout, with up to N total attempts. Transient classes are retried
(Anthropic 529, OpenAI 5xx, Deepgram 5xx, generic httpx network errors,
in-flight timeouts); permanent classes are not (4xx, parse errors, plain
`ValueError`). A shared `total_timeout_seconds` deadline caps the whole
listen call, the speech step included. When the deadline ends the speech step,
the reply has the text and the emotion, and `audio_url` is null. Do not use more
than 13: the robot stops the request after 15 s, and its time also includes the
connection and the upload of the audio. Use a lower value if these two take more
than 2 s on your network.

The sidecar uses its connection to Deepgram or ElevenLabs again when the next
call comes within 60 seconds, so that reply starts sooner. If the provider closes
the connection while a call is on its way, the sidecar sends the call again on a
new connection. This second send does not count as an attempt, so it also occurs
with `stt_max_attempts=1`, and the provider can get the same call two times.

Tunables in `.env` (defaults shown):

```sh
stt_timeout_seconds=10.0
llm_timeout_seconds=20.0
total_timeout_seconds=13.0
stt_max_attempts=2
llm_max_attempts=2
retry_initial_backoff_seconds=0.5
```

`*_max_attempts = 1` disables retries for that stage; the per-stage timeout
still applies.

## Docker

A multi-stage Dockerfile and a compose service for local dev:

```bash
docker compose up --build
```

`personas/` is bind-mounted read-only so you can edit prompts on the host
without rebuilding. The HuggingFace model cache lives in a named volume
(`hf-cache`) so faster-whisper weights survive container rebuilds.

The runtime image installs `libsndfile1` for `faster-whisper`'s audio path,
runs as a non-root `sidecar` user, and exposes `8080`.

## systemd

A user-service example lives at `systemd/stackchan-sidecar.service`. To
install:

```bash
mkdir -p ~/.config/systemd/user
cp systemd/stackchan-sidecar.service ~/.config/systemd/user/
# edit paths inside the unit if your checkout is somewhere other than
# ~/Git/stackchan-kai/sidecar
systemctl --user daemon-reload
systemctl --user enable --now stackchan-sidecar
journalctl --user -u stackchan-sidecar -f
```

## Quality gates

```bash
uv run ruff format --check .
uv run ruff check .
uv run mypy .
uv run pytest
```

CI runs all four on any PR touching `sidecar/**`.
