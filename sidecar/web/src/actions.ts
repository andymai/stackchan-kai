import { ensureSession } from "./session";

// Companion → sidecar → firmware command relays. The companion never
// holds the firmware bearer token; the sidecar injects it before the
// proxied POST.

// Only the sidecar puts its reason in `detail`. The error page of a proxy can
// hold anything, so it gets the status text.
async function failureReason(r: Response): Promise<string> {
  const body: unknown = await r.json().catch(() => null);
  const detail = (body as { detail?: unknown } | null)?.detail;
  return typeof detail === "string" ? detail : r.statusText;
}

async function firmwareCmd(name: string, body: unknown): Promise<void> {
  const r = await fetch(`/v1/firmware-cmd/${name}`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(body ?? {}),
  });
  if (r.status === 401) {
    // No retry after the sign-in: the microphone opens only when a person
    // presses the button, and the sign-in can come much later.
    await ensureSession(
      "The robot did not get your command. Sign in, then press the button again.",
    );
  }
  if (!r.ok) {
    throw new Error(`firmware-cmd ${name} failed: ${r.status} ${await failureReason(r)}`);
  }
}

const DEFAULT_LISTEN_MS = 5000;
const DEFAULT_HOLD_MS = 30_000;

export async function startListen(durationMs: number = DEFAULT_LISTEN_MS): Promise<void> {
  await firmwareCmd("listen", { duration_ms: durationMs });
}

export async function setEmotion(
  emotion: string,
  holdMs: number = DEFAULT_HOLD_MS,
): Promise<void> {
  await firmwareCmd("emotion", { emotion, hold_ms: holdMs });
}

export const EMOTION_CHIPS: readonly { id: string; label: string }[] = [
  { id: "neutral", label: "Neutral" },
  { id: "happy", label: "Happy" },
  { id: "sad", label: "Sad" },
  { id: "sleepy", label: "Sleepy" },
  { id: "surprised", label: "Surprised" },
  { id: "angry", label: "Angry" },
  { id: "loved", label: "Loved" },
  { id: "curious", label: "Curious" },
] as const;
