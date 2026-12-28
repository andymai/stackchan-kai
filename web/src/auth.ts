import type { Settings } from "./types";

const TOKEN_KEY = "stackchan-auth-token";
const LOOKUP_TIMEOUT_MS = 3000;

export function getAuthToken(): string {
  return localStorage.getItem(TOKEN_KEY) ?? "";
}

export function setAuthToken(token: string): void {
  if (token) {
    localStorage.setItem(TOKEN_KEY, token);
  } else {
    localStorage.removeItem(TOKEN_KEY);
  }
}

function authHeaders(extra: HeadersInit = {}): HeadersInit {
  const token = getAuthToken();
  if (!token) return extra;
  return { ...extra, Authorization: `Bearer ${token}` };
}

const SET_TOKEN_HELP = {
  empty: "The robot has no token. Set auth.token in STACKCHAN.RON on the SD card, then restart.",
  "no card":
    "The robot has no SD card. Set auth.token in STACKCHAN.RON on a card, put it in, then restart.",
};

// GET /settings shows a configured token as "***" and answers 503 when no
// config is loaded.
async function robotTokenState(): Promise<"set" | "unknown" | keyof typeof SET_TOKEN_HELP> {
  try {
    const res = await fetch("/settings", { signal: AbortSignal.timeout(LOOKUP_TIMEOUT_MS) });
    if (res.status === 503) return "no card";
    if (!res.ok) return "unknown";
    const config = (await res.json()) as Settings;
    return config.auth.token === "" ? "empty" : "set";
  } catch {
    return "unknown";
  }
}

export async function authedFetch(
  path: string,
  init: RequestInit = {},
): Promise<Response> {
  let res = await fetch(path, { ...init, headers: authHeaders(init.headers) });
  if (res.status === 401) {
    const state = await robotTokenState();
    if (state === "empty" || state === "no card") {
      // Not a toast: these steps take longer to read than a toast stays open.
      alert(SET_TOKEN_HELP[state]);
      return res;
    }
    const help =
      state === "unknown"
        ? " If the robot has none, set auth.token in STACKCHAN.RON on the SD card, then restart."
        : "";
    const next = prompt(`Auth token required.${help} Enter Bearer token:`, getAuthToken());
    if (next != null) {
      setAuthToken(next);
      res = await fetch(path, { ...init, headers: authHeaders(init.headers) });
    }
  }
  return res;
}

export async function postJson(path: string, body: unknown): Promise<void> {
  const res = await authedFetch(path, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: body == null ? "" : JSON.stringify(body),
  });
  if (!res.ok) {
    const text = await res.text().catch(() => "");
    throw new Error(`${res.status}: ${text || res.statusText}`);
  }
}

export async function putJson(path: string, body: unknown): Promise<void> {
  const res = await authedFetch(path, {
    method: "PUT",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(body),
  });
  if (!res.ok) {
    const text = await res.text().catch(() => "");
    throw new Error(`${res.status}: ${text || res.statusText}`);
  }
}
