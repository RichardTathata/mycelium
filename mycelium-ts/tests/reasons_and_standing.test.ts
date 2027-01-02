/** What a caller reads off an answer: a cancel's reason, a grant's state, an audit record's standing. No node: fetch is replaced. */
import { A2aClient, A2aError, ActionRefusedError, auditStands, CalleeRefusedError, GrantNotIssuedError, McpClient, MyceliumAgent } from "../src/index";

const realFetch = globalThis.fetch;
afterAll(() => { globalThis.fetch = realFetch; });
let seen: string[] = [];
function answers(body: unknown, status = 200): void {
  seen = [];
  globalThis.fetch = (async (input: unknown) => {
    const url = new URL(String(input));
    seen.push(url.pathname + url.search);
    return new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json" } });
  }) as typeof fetch;
}
const failure = (p: Promise<unknown>) => p.then(() => undefined, (e: unknown) => e);

test.each([
  [{ reason: "cancel_not_standing" }, "cancel_not_standing", undefined],
  [{ reason: "authority_not_established", detail: "call_mandate_not_established", cause: "barred" }, "authority_not_established", "barred"],
  [undefined, undefined, undefined],
])("a cancel says why it was refused: %j", async (data, reason, cause) => {
  answers({ jsonrpc: "2.0", id: 1, error: { code: -32603, message: "m", data } });
  const e = (await failure(new A2aClient("http://gw").cancel("t-1"))) as A2aError;
  expect(e).toBeInstanceOf(A2aError);
  expect([e.code, e.reason, e.mandateCause]).toEqual([-32603, reason, cause]);
});

test.each([["mandate_revoked", true], [undefined, false]])("a refusal for a revoked mandate is read from its data: %s", async (detail, revoked) => {
  const data = { reason: "action_denied", detail };
  answers({ jsonrpc: "2.0", id: 1, error: { code: -32030, message: "m", data } });
  const e = (await failure(new A2aClient("http://gw").cancel("t-1"))) as ActionRefusedError;
  expect(e).toBeInstanceOf(ActionRefusedError);
  expect([e.denied, e.mandateRevoked]).toEqual([true, revoked]);
  expect(new CalleeRefusedError("n", 403, { reason: "action_denied", data }).mandateRevoked).toBe(revoked);
  expect(new CalleeRefusedError("n", 403, { reason: "action_denied" }).mandateRevoked).toBe(false);
});

test.each(["barred", "revoked", "refused", "expired"])("a wait for a grant ends in the state the node gave: %s", async (state) => {
  answers({ ok: true, state, detail: "d" });
  const e = (await failure(new McpClient("http://gw").waitForGrant("r-1"))) as GrantNotIssuedError;
  expect(e).toBeInstanceOf(GrantNotIssuedError);
  expect(e.state).toBe(state);
});

test("the rows of a request are read", async () => {
  const rows = [{ key: "grant/a/r/1", state: "barred" }];
  answers({ ok: true, request: "r/1", grants: rows, now_ms: 1 });
  expect(await new MyceliumAgent().grantsIssued("r/1")).toEqual(rows);
  expect(seen).toEqual(["/gateway/grants/issued/r%2F1"]);
});

test("an audit record counts only where it is attested", async () => {
  const standings = [{ is: "attested", basis: "current_key" }, { is: "unattested", basis: "key_stolen" }, { is: "conflict", basis: "two_branches" }, null, undefined];
  answers({ streams: [{ node: "n", records: standings.map((standing, seq) => ({ seq, standing })) }], refusals_not_recorded: { presenters: 0, most: [] } });
  const answer = await new MyceliumAgent().audit({ node: "127.0.0.1:7946", limit: 5 });
  expect(answer.streams[0].records.filter(auditStands).map((r) => r.seq)).toEqual([0]);
  expect(seen).toEqual(["/gateway/audit?node=127.0.0.1%3A7946&limit=5"]);
  await new MyceliumAgent().audit();
  expect(seen[1]).toBe("/gateway/audit");
});
