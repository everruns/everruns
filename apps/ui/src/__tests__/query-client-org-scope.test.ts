/**
 * Cached data belongs to the org it was fetched in.
 *
 * Most keys carry the org by convention; the hash makes it structural, so a
 * call site that forgets (or a response that lands after an org switch) cannot
 * put one org's data where another org's is read.
 */
import { authQueryKeys } from "@/lib/auth-query-keys";
import { dehydrate, hydrate } from "@tanstack/react-query";
import { ApiError } from "@/lib/api/client";
import { createAppQueryClient, shouldRetryQuery } from "@/lib/query-client";
import { setActiveOrgId } from "@/lib/api/active-org";
import { queryKeys } from "@/lib/query-keys";

beforeEach(() => {
  setActiveOrgId(null);
});

test("the same key holds different data per org", () => {
  const client = createAppQueryClient();

  setActiveOrgId("org_personal");
  client.setQueryData(queryKeys.harnesses.list(), ["personal-harness"]);
  setActiveOrgId("org_test1");
  client.setQueryData(queryKeys.harnesses.list(), ["test1-harness"]);

  expect(client.getQueryData(queryKeys.harnesses.list())).toEqual(["test1-harness"]);
  setActiveOrgId("org_personal");
  expect(client.getQueryData(queryKeys.harnesses.list())).toEqual(["personal-harness"]);
});

test("a key with no org in it still reads cold in another org", () => {
  // The durable lists are org-scoped data under an org-free key.
  const client = createAppQueryClient();

  setActiveOrgId("org_personal");
  client.setQueryData(["durable", "workers"], ["worker-1"]);
  setActiveOrgId("org_test1");

  expect(client.getQueryData(["durable", "workers"])).toBeUndefined();
});

test("hierarchical invalidation still matches on key structure", async () => {
  const client = createAppQueryClient();
  setActiveOrgId("org_test1");
  client.setQueryData(queryKeys.sessions.filtered("org_test1", "threads", 0, 100), []);

  await client.invalidateQueries({ queryKey: queryKeys.sessions.all() });

  expect(
    client.getQueryState(queryKeys.sessions.filtered("org_test1", "threads", 0, 100))
      ?.isInvalidated,
  ).toBe(true);
});

test("a server render's entries hydrate in the org it rendered for", () => {
  // The server hashes under the request's `everruns_org` cookie; the browser
  // publishes that same value before children hydrate. Were the two to
  // disagree, every seeded page would silently refetch.
  const server = createAppQueryClient(() => "org_test1");
  server.setQueryData([...queryKeys.harnesses.list(), "org_test1"], ["seeded"]);

  const browser = createAppQueryClient();
  setActiveOrgId("org_test1");
  hydrate(browser, dehydrate(server));

  expect(browser.getQueryData([...queryKeys.harnesses.list(), "org_test1"])).toEqual(["seeded"]);
});

test("account identity and public auth config stay stable across organization switches", () => {
  const client = createAppQueryClient();
  setActiveOrgId("org_a");
  client.setQueryData(authQueryKeys.user(), { id: "viewer", name: "Northstar" });
  client.setQueryData(authQueryKeys.config(), { mode: "full" });
  client.setQueryData(authQueryKeys.personalAccessTokens(), ["private-list"]);
  setActiveOrgId("org_b");
  expect(client.getQueryData(authQueryKeys.user())).toEqual({ id: "viewer", name: "Northstar" });
  expect(client.getQueryData(authQueryKeys.config())).toEqual({ mode: "full" });
  expect(client.getQueryData(authQueryKeys.personalAccessTokens())).toBeUndefined();
  client.clear();
  expect(client.getQueryData(authQueryKeys.user())).toBeUndefined();
});

test("4xx answers are final", () => {
  for (const status of [400, 401, 403, 404, 409, 429]) {
    expect(shouldRetryQuery(0, new ApiError(status, "x"))).toBe(false);
  }
});

test("server errors and network failures retry once", () => {
  expect(shouldRetryQuery(0, new ApiError(503, "Service Unavailable"))).toBe(true);
  expect(shouldRetryQuery(1, new ApiError(503, "Service Unavailable"))).toBe(false);
  expect(shouldRetryQuery(0, new TypeError("Failed to fetch"))).toBe(true);
  expect(shouldRetryQuery(1, new TypeError("Failed to fetch"))).toBe(false);
});
