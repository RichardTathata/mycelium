/** The error for an answer that is not 2xx: its status and the reason the node gave, a payload's limit for one. */
export async function refusal(what: string, r: Response): Promise<Error> {
  const text = await r.text().catch(() => "");
  let reason = text;
  try {
    const error = (JSON.parse(text) as { error?: unknown } | null)?.error;
    if (typeof error === "string") reason = error;
  } catch { /* not JSON: shown as it is */ }
  return new Error(`${what} failed: ${r.status}${reason ? `: ${reason.slice(0, 500)}` : ""}`);
}
