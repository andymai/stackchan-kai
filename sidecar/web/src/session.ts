// EventSource cannot send an Authorization header, so the page exchanges the
// sidecar token for a session cookie. The sidecar ends a session after 30 days
// and at a restart, and closes its streams, so each stream asks for a session
// before it connects.

const SESSION_URL = "/v1/companion/session";

const dialogEl = document.getElementById("login") as HTMLDialogElement;
const formEl = document.getElementById("login-form") as HTMLFormElement;
const tokenEl = document.getElementById("login-token") as HTMLInputElement;
const noticeEl = document.getElementById("login-notice")!;
const errorEl = document.getElementById("login-error")!;
const submitEl = document.getElementById("login-submit") as HTMLButtonElement;

async function hasSession(): Promise<boolean> {
  const r = await fetch(SESSION_URL);
  if (!r.ok && r.status !== 401) {
    throw new Error(`session check failed: ${r.status} ${r.statusText}`);
  }
  return r.ok;
}

async function logIn(token: string): Promise<string | null> {
  let r: Response;
  try {
    r = await fetch(SESSION_URL, {
      method: "POST",
      headers: { Authorization: `Bearer ${token}` },
    });
  } catch {
    return "The sidecar did not answer. Try again.";
  }
  if (r.ok) return null;
  if (r.status === 401) return "This token is not correct.";
  if (r.status === 403) {
    return "The sidecar refused this address. A proxy must send the original Host header.";
  }
  return `The sidecar answered with an error (${r.status}).`;
}

formEl.addEventListener("submit", async (ev) => {
  ev.preventDefault();
  if (submitEl.disabled) return;
  submitEl.disabled = true;
  submitEl.classList.add("is-loading");
  errorEl.textContent = "";
  const error = await logIn(tokenEl.value.trim());
  submitEl.disabled = false;
  submitEl.classList.remove("is-loading");
  if (error === null) {
    formEl.reset();
    dialogEl.close();
  } else {
    errorEl.textContent = error;
    tokenEl.select();
  }
});

async function askForSession(): Promise<void> {
  if (await hasSession()) return;
  const closed = new Promise<void>((resolve) => {
    dialogEl.addEventListener("close", () => resolve(), { once: true });
  });
  dialogEl.showModal();
  await closed;
}

let pending: Promise<void> | null = null;

// The dialog shows `notice` until the page has a session.
export function ensureSession(notice = ""): Promise<void> {
  if (notice) noticeEl.textContent = notice;
  pending ??= askForSession().finally(() => {
    pending = null;
    noticeEl.textContent = "";
  });
  return pending;
}
