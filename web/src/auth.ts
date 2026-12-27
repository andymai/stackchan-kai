import type { Settings } from "./types";

const TOKEN_KEY = "stackchan-auth-token";
const HELP_TIMEOUT_MS = 3000;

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

// What to do when no token can work, or null when the robot has one or the
// lookup fails. GET /settings shows a configured token as "***" and answers
// 503 when no config is loaded.
async function missingTokenHelp(): Promise<string | null> {
  try {
    const res = await fetch("/settings", { signal: AbortSignal.timeout(HELP_TIMEOUT_MS) });
    if (res.status === 503) {
      return "The robot has no SD card. Set auth.token in STACKCHAN.RON on a card, put it in, then restart.";
    }
    if (!res.ok) return null;
    const config = (await res.json()) as Settings;
    if (config.auth.token !== "") return null;
    return "The robot has no token. Set auth.token in STACKCHAN.RON on the SD card, then restart.";
  } catch {
    return null;
  }
}

export async function authedFetch(
  path: string,
  init: RequestInit = {},
): Promise<Response> {
  let res = await fetch(path, { ...init, headers: authHeaders(init.headers) });
  if (res.status === 401) {
    const help = await missingTokenHelp();
    if (help != null) {
      // Not a toast: these steps take longer to read than a toast stays open.
      alert(help);
      return res;
    }
    const next = prompt("Auth token required. Enter Bearer token:", getAuthToken());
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
