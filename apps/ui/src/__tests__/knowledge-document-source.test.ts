import { knowledgeFileSource } from "@/components/knowledge/knowledge-file-source";
import type { KnowledgeCollection } from "@/lib/api/knowledge";

jest.mock("@/components/files", () => ({ getPreviewType: () => "pdf" }));

describe("version-pinned Knowledge document originals", () => {
  const originalFetch = global.fetch;
  afterEach(() => {
    global.fetch = originalFetch;
    jest.restoreAllMocks();
  });
  it("makes historical files read-only even for collection managers", () => {
    const source = knowledgeFileSource(
      {
        id: "kn_test",
        sources: [{ id: "managed", kind: "managed" }],
      } as unknown as KnowledgeCollection,
      true,
      undefined,
      "historical-version",
    );
    expect(source.writes).toBeUndefined();
    expect(source.version?.("/invoice.pdf")).toBe("historical-version");
  });
  it("keeps all document requests on the captured revision", async () => {
    global.fetch = jest.fn().mockResolvedValue({ ok: true, json: async () => ({}) });
    const source = knowledgeFileSource(
      { id: "kn_test", sources: [] } as unknown as KnowledgeCollection,
      false,
    );
    await source.document!("/invoice.pdf", "captured-version");
    expect((global.fetch as jest.Mock).mock.calls[0][0]).toContain("version=captured-version");
    expect(source.pageUrl!("/invoice.pdf", 1, "captured-version")).toContain(
      "version=captured-version",
    );
    expect(source.downloadUrl("/invoice.pdf", "captured-version")).toContain(
      "version=captured-version",
    );
  });
  it("previews bounded historical bytes with their pinned version", async () => {
    const reader = {
      read: jest
        .fn()
        .mockResolvedValueOnce({ done: false, value: new Uint8Array([37, 80]) })
        .mockResolvedValueOnce({ done: false, value: new Uint8Array([68, 70]) })
        .mockResolvedValueOnce({ done: true }),
      releaseLock: jest.fn(),
    };
    global.fetch = jest
      .fn()
      .mockResolvedValue({ ok: true, headers: new Headers(), body: { getReader: () => reader } });
    const source = knowledgeFileSource(
      { id: "kn_test", sources: [] } as unknown as KnowledgeCollection,
      false,
      undefined,
      "historical-version",
    );
    expect((await source.read("/invoice.pdf")).content).toBe("JVBERg==");
    expect(reader.releaseLock).toHaveBeenCalled();
  });
  it("bounds a stream when the response has no declared size", async () => {
    const cancel = jest.fn().mockResolvedValue(undefined);
    const reader = {
      read: jest
        .fn()
        .mockResolvedValue({ done: false, value: new Uint8Array(8 * 1024 * 1024 + 1) }),
      cancel,
      releaseLock: jest.fn(),
    };
    global.fetch = jest
      .fn()
      .mockResolvedValue({ ok: true, headers: new Headers(), body: { getReader: () => reader } });
    const source = knowledgeFileSource(
      { id: "kn_test", sources: [] } as unknown as KnowledgeCollection,
      false,
      undefined,
      "historical-version",
    );
    expect((await source.read("/invoice.pdf")).content).toBeUndefined();
    expect(cancel).toHaveBeenCalled();
    expect(reader.releaseLock).toHaveBeenCalled();
  });
  it("checks the historical response size before reading a preview", async () => {
    const read = jest.fn(() => {
      throw new Error("Oversized original was buffered");
    });
    const cancel = jest.fn().mockResolvedValue(undefined);
    const fetcher = jest.fn().mockResolvedValue({
      ok: true,
      headers: new Headers({ "Content-Length": String(1024 ** 4) }),
      body: { cancel },
      arrayBuffer: read,
    });
    global.fetch = fetcher;
    const source = knowledgeFileSource(
      { id: "kn_test", sources: [] } as unknown as KnowledgeCollection,
      false,
      undefined,
      "historical-version",
    );
    const file = await source.read("/invoice.pdf");
    expect(file.content).toBeUndefined();
    expect(read).not.toHaveBeenCalled();
    expect(cancel).toHaveBeenCalled();
    expect(fetcher.mock.calls[0][0]).toContain("version=historical-version");
  });
});
