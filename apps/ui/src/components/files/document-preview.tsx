"use client";

// Document content is untrusted. Parse XML into inert data, render only React
// elements, and load page images only through the authorized FileSource adapter.
import { useEffect, useState, type ReactNode } from "react";
import { useUiTranslations } from "@/providers/locale-provider";

type IRNode = Record<string, unknown> | string;
type ElementNode = {
  name: string;
  id: string;
  attributes: Record<string, string>;
  children: IRNode[];
};
export type DocumentRepresentation = {
  representation_id?: string;
  page_count?: number;
  document: { ir_version: number; nodes: IRNode[] };
  layout?: unknown;
  fragments?: { element_id: string; page?: number; bbox?: number[] }[];
};
type Selected = { id: string; page?: number; bbox?: number[] };
const hidden = new Set([
  "head",
  "custom",
  "label",
  "thread",
  "xref",
  "href",
  "layer",
  "location",
  "src",
  "description",
  "summary",
  "default_resolution",
]);

export function parseDocLang(content: string): DocumentRepresentation {
  if (content.length > 8 * 1024 * 1024 || /<!DOCTYPE|<!ENTITY/i.test(content))
    throw new Error("Invalid document");
  const xml = new DOMParser().parseFromString(content, "application/xml");
  if (
    xml.querySelector("parsererror") ||
    xml.documentElement.localName !== "doclang" ||
    (xml.documentElement.namespaceURI &&
      xml.documentElement.namespaceURI !== "https://www.doclang.ai/ns/v0")
  )
    throw new Error("Invalid document");
  let count = 0;
  let serial = 0;
  function convert(node: Node, depth: number, custom = false): IRNode {
    if (++count > 50_000 || depth > 128) throw new Error("Document exceeds preview limits");
    if (node.nodeType === Node.TEXT_NODE || node.nodeType === Node.CDATA_SECTION_NODE)
      return { Text: node.textContent ?? "" };
    const element = node as Element;
    if (!custom && element.namespaceURI && element.namespaceURI !== "https://www.doclang.ai/ns/v0")
      throw new Error("Unsupported document namespace");
    custom = custom || element.localName === "custom" || element.localName === "head";
    const id = `e${++serial}`;
    const children = Array.from(element.childNodes)
      .filter(
        (n) =>
          n.nodeType === Node.ELEMENT_NODE ||
          n.nodeType === Node.TEXT_NODE ||
          n.nodeType === Node.CDATA_SECTION_NODE,
      )
      .map((n) => convert(n, depth + 1, custom));
    return {
      Element: {
        name: element.localName,
        id,
        attributes: Object.fromEntries(
          Array.from(element.attributes).map((a) => [a.name, a.value]),
        ),
        children,
      },
    };
  }
  return { document: { ir_version: 3, nodes: [convert(xml.documentElement, 0)] } };
}
const role = (e: ElementNode) => e.name.split(":").at(-1) ?? e.name;
function element(node: IRNode): ElementNode | undefined {
  const value =
    typeof node === "object" && node ? (node.Element as ElementNode | undefined) : undefined;
  // Rust omits empty collections; direct XML imports already carry them.
  return value
    ? { ...value, attributes: value.attributes ?? {}, children: value.children ?? [] }
    : undefined;
}
function property(e: ElementNode, name: string) {
  return e.children.map(element).find((c) => c && role(c) === name);
}
function text(nodes: IRNode[]): string {
  return nodes
    .map((n) =>
      typeof n !== "string" && typeof n.Text === "string"
        ? n.Text
        : element(n)
          ? text(element(n)!.children)
          : "",
    )
    .join("");
}
function safeLink(uri: string | undefined) {
  if (!uri) return undefined;
  try {
    const u = new URL(uri, "https://invalid.local/");
    return ["https:", "http:", "mailto:"].includes(u.protocol) ? uri : undefined;
  } catch {
    return undefined;
  }
}

// Resolve OTSL merge tokens without allocating a grid from untrusted span values.
export function doclangTable(nodes: IRNode[]) {
  type Cell = { children: IRNode[]; header: boolean; rowSpan: number; colSpan: number };
  const rows: Cell[][] = [[]];
  const grid: Cell[][] = [[]];
  let row = 0;
  let active: Cell | undefined;
  let cells = 0;
  for (const n of nodes) {
    const e = element(n);
    const name = e && role(e);
    if (name === "nl") {
      rows.push([]);
      grid.push([]);
      row++;
      active = undefined;
      continue;
    }
    if (["fcel", "ecel", "ched", "rhed", "corn", "srow"].includes(name ?? "")) {
      if (++cells > 10_000) throw new Error("Table exceeds preview limits");
      active = {
        children: [],
        header: ["ched", "rhed", "corn"].includes(name!),
        rowSpan: 1,
        colSpan: 1,
      };
      rows[row].push(active);
      grid[row].push(active);
      continue;
    }
    if (["lcel", "ucel", "xcel"].includes(name ?? "")) {
      if (++cells > 10_000) throw new Error("Table exceeds preview limits");
      const cell = name === "lcel" ? grid[row].at(-1) : grid[row - 1]?.[grid[row].length];
      if (!cell) throw new Error("Invalid table continuation");
      grid[row].push(cell);
      if (name === "lcel") cell.colSpan++;
      if (name === "ucel") cell.rowSpan++;
      active = undefined;
      continue;
    }
    if (e && (hidden.has(role(e)) || role(e) === "caption")) continue;
    if (active) active.children.push(n);
  }
  return rows.filter((r) => r.length);
}

export function DocumentPreview({
  representation,
  pageUrl,
  focusElement,
}: {
  representation: DocumentRepresentation;
  pageUrl?: (page: number) => string | undefined;
  focusElement?: string;
}) {
  const ui = useUiTranslations();
  const [selected, setSelected] = useState<Selected>();
  const fragmentById = new Map(
    representation.fragments?.map((fragment) => [fragment.element_id, fragment]),
  );
  const sourceButton = (location: Selected) =>
    location.page && pageUrl ? (
      <button
        type="button"
        className="ml-2 rounded px-1 text-xs text-muted-foreground hover:bg-muted"
        aria-label={ui("Original page")}
        onClick={() => setSelected(location)}
      >
        ↗
      </button>
    ) : null;
  useEffect(() => {
    if (focusElement) document.getElementById(focusElement)?.scrollIntoView?.({ block: "center" });
  }, [focusElement, representation]);
  let currentPage: number | undefined = representation.fragments?.some((fragment) => fragment.page)
    ? 1
    : undefined;
  let defaults = [512, 512];
  let count = 0;
  const renderNodes = (nodes: IRNode[], path = "e", depth = 0, inline = false): ReactNode =>
    nodes.map((n, index) => {
      if (++count > 50_000 || depth > 128) throw new Error("Document exceeds preview limits");
      const key = `${path}.${index}`;
      if (typeof n === "string")
        return n === "LineBreak" ? (
          <br key={key} />
        ) : n === "ThematicBreak" ? (
          <hr key={key} />
        ) : null;
      if (typeof n.Text === "string") return n.Text;
      const e = element(n);
      const render = (children: IRNode[], inline = false) => (
        <>{renderNodes(children, key, depth + 1, inline)}</>
      );
      if (e) {
        const name = role(e);
        if (hidden.has(name)) return null;
        if (name === "page_break") {
          currentPage = (currentPage ?? 1) + 1;
          return <hr key={key} className="my-4 border-border" />;
        }
        const locations = e.children
          .map(element)
          .filter((x): x is ElementNode => !!x && role(x) === "location");
        const bbox =
          locations.length === 4
            ? locations.map(
                (l, axis) =>
                  Number(l.attributes.value) /
                  Number(l.attributes.resolution ?? defaults[axis % 2]),
              )
            : undefined;
        if (bbox && currentPage === undefined) currentPage = 1;
        const page = currentPage;
        const body = e.children.filter((c) => !element(c) || !hidden.has(role(element(c)!)));
        if (name === "doclang" || name === "group") {
          const resolution = property(e, "head");
          const value = resolution && property(resolution, "default_resolution");
          if (value)
            defaults = [
              Number(value.attributes.width ?? 512),
              Number(value.attributes.height ?? 512),
            ];
          return <div key={key}>{render(body)}</div>;
        }
        const captions = e.children
          .map(element)
          .filter((c): c is ElementNode => !!c && role(c) === "caption");
        let content: ReactNode;
        if (name === "heading") {
          const level = Math.min(6, Math.max(1, Number(e.attributes.level ?? 1)));
          content = (
            <div role="heading" aria-level={level} className="mb-2 mt-4 font-semibold">
              {render(body)}
            </div>
          );
        } else if (["table", "tabular", "index"].includes(name))
          content = (
            <table className="my-3 w-full border-collapse text-sm">
              {captions.length > 0 && (
                <caption>
                  {captions.map((c) => (
                    <div key={c.id}>{render(c.children)}</div>
                  ))}
                </caption>
              )}
              <tbody>
                {doclangTable(e.children).map((row, r) => (
                  <tr key={r}>
                    {row.map((cell, c) =>
                      cell.header ? (
                        <th
                          key={c}
                          colSpan={cell.colSpan}
                          rowSpan={cell.rowSpan}
                          className="border border-border p-2 text-left"
                        >
                          {render(cell.children)}
                        </th>
                      ) : (
                        <td
                          key={c}
                          colSpan={cell.colSpan}
                          rowSpan={cell.rowSpan}
                          className="border border-border p-2"
                        >
                          {render(cell.children)}
                        </td>
                      ),
                    )}
                  </tr>
                ))}
              </tbody>
            </table>
          );
        else if (name === "list") {
          const items: IRNode[][] = [];
          for (const child of body) {
            if (element(child) && role(element(child)!) === "ldiv")
              items.push(element(child)!.children);
            else items.at(-1)?.push(child);
          }
          const Tag = e.attributes.class === "ordered" ? "ol" : "ul";
          content = (
            <Tag
              className={
                Tag === "ol"
                  ? "my-2 ml-6 list-outside list-decimal"
                  : "my-2 ml-6 list-outside list-disc"
              }
            >
              {items.map((item, i) => (
                <li key={i}>{render(item)}</li>
              ))}
            </Tag>
          );
        } else if (name === "bold") return <strong key={key}>{render(body, true)}</strong>;
        else if (name === "italic") return <em key={key}>{render(body, true)}</em>;
        else if (name === "strikethrough") return <s key={key}>{render(body, true)}</s>;
        else if (name === "superscript") return <sup key={key}>{render(body, true)}</sup>;
        else if (name === "subscript") return <sub key={key}>{render(body, true)}</sub>;
        else if (name === "code" || name === "formula")
          return (
            <code key={key} className="whitespace-pre-wrap rounded bg-muted px-1 font-mono">
              {text(body)}
            </code>
          );
        else if (name === "content")
          return (
            <span key={key} className="whitespace-pre-wrap">
              {text(body)}
            </span>
          );
        else if (name === "checkbox")
          return (
            <input key={key} type="checkbox" disabled checked={e.attributes.class === "selected"} />
          );
        else if (name === "picture")
          content = (
            <figure>
              {render(body.filter((n) => !element(n) || role(element(n)!) !== "caption"))}
              {captions.length > 0 && (
                <figcaption>
                  {captions.map((c) => (
                    <div key={c.id}>{render(c.children)}</div>
                  ))}
                </figcaption>
              )}
            </figure>
          );
        else if (name === "text") {
          const link = safeLink(property(e, "href")?.attributes.uri);
          content = link ? (
            <a href={link} rel="noreferrer noopener" className="underline">
              {render(body, true)}
            </a>
          ) : (
            <span className="whitespace-pre-wrap">{render(body, true)}</span>
          );
        } else content = render(body);
        const Tag = name === "text" && inline ? "span" : "div";
        return (
          <Tag
            key={key}
            id={e.id}
            data-element-id={e.id}
            className={
              name === "text" ? "rounded hover:bg-muted/40" : "my-1 rounded hover:bg-muted/40"
            }
          >
            {content}
            {sourceButton({ id: e.id, page, bbox })}
          </Tag>
        );
      }
      const [kind, raw] = Object.entries(n)[0] ?? [];
      const data = raw as {
        children?: IRNode[];
        level?: number;
        code?: string;
        tex?: string;
        url?: string;
        alt?: string;
        label?: string;
        ordered?: boolean;
        start?: number;
        items?: { children: IRNode[]; checked?: boolean }[];
        headers?: { children: IRNode[]; colspan?: number; rowspan?: number }[];
        rows?: { children: IRNode[]; colspan?: number; rowspan?: number }[][];
        caption?: IRNode[];
        source?: { page?: number };
      };
      if (!data) return null;
      const children = data.children ?? [];
      const locator = fragmentById.get(key);
      const selectedLocation: Selected = {
        id: key,
        page: locator?.page ?? data.source?.page,
        bbox: locator?.bbox,
      };
      if (kind === "Paragraph")
        return (
          <p key={key} id={key} className="my-2">
            {render(children)}
            {sourceButton(selectedLocation)}
          </p>
        );
      if (kind === "Heading")
        return (
          <div
            key={key}
            id={key}
            role="heading"

            aria-level={data.level ?? 1}
            className="mb-2 mt-4 font-semibold"
          >
            {render(children)}
            {sourceButton(selectedLocation)}
          </div>
        );
      if (kind === "Bold") return <strong key={key}>{render(children)}</strong>;
      if (kind === "Italic") return <em key={key}>{render(children)}</em>;
      if (kind === "Strikethrough") return <s key={key}>{render(children)}</s>;
      if (kind === "BlockQuote")
        return (
          <blockquote key={key} id={key} className="my-2 border-l-2 pl-3">
            {render(children)}
            {sourceButton(selectedLocation)}
          </blockquote>
        );
      if (kind === "CodeBlock" || kind === "MathBlock")
        return (
          <pre
            key={key}
            id={key}

            className="my-2 whitespace-pre-wrap rounded bg-muted p-3"
          >
            {data.code ?? data.tex}
            {sourceButton(selectedLocation)}
          </pre>
        );
      if (kind === "InlineCode" || kind === "Math")
        return <code key={key}>{typeof raw === "string" ? raw : data.tex}</code>;
      if (kind === "Link") {
        const href = safeLink(data.url);
        return href ? (
          <a key={key} href={href} className="underline">
            {render(children)}
          </a>
        ) : (
          render(children)
        );
      }
      if (kind === "List")
        return (
          <ol
            key={key}
            start={data.start}
            className={data.ordered ? "ml-6 list-decimal" : "ml-6 list-disc"}
          >
            {data.items?.map((i, k) => (
              <li key={k}>
                {i.checked !== undefined && <input type="checkbox" disabled checked={i.checked} />}
                {render(i.children)}
                {k === 0 && sourceButton(selectedLocation)}
              </li>
            ))}
          </ol>
        );
      if (kind === "Table")
        return (
          <table key={key} id={key} className="my-3 w-full border-collapse">
            <caption className="text-right">{sourceButton(selectedLocation)}</caption>
            <tbody>
              {[data.headers ?? [], ...(data.rows ?? [])].map((row, r) => (
                <tr key={r}>
                  {row.map((cell, c) => (
                    <td
                      key={c}
                      colSpan={cell.colspan ?? 1}
                      rowSpan={cell.rowspan ?? 1}
                      className="border border-border p-2"
                    >
                      {render(cell.children)}
                    </td>
                  ))}
                </tr>
              ))}
            </tbody>
          </table>
        );
      if (kind === "Image") return <span key={key}>{data.alt}</span>;
      if (kind === "FootnoteReference") return <sup key={key}>{data.label}</sup>;
      if (kind === "FootnoteDefinition")
        return (
          <aside key={key}>
            {data.label}: {render(children)}
          </aside>
        );
      if (kind === "DefinitionList") {
        const definitions = raw as { items: { term: IRNode[]; definitions: IRNode[][] }[] };
        return (
          <dl key={key}>
            {definitions.items.map((item, i) => (
              <div key={i}>
                <dt className="font-medium">{render(item.term)}</dt>
                {item.definitions.map((definition, j) => (
                  <dd key={j} className="ml-4">
                    {render(definition)}
                  </dd>
                ))}
              </div>
            ))}
          </dl>
        );
      }
      if (kind === "Figure")
        return (
          <figure key={key} id={key}>
            {render(children)}
            {data.caption && <figcaption>{render(data.caption)}</figcaption>}
            {sourceButton(selectedLocation)}
          </figure>
        );
      if (kind === "LineBreak") return <br key={key} />;
      if (kind === "ThematicBreak") return <hr key={key} />;
      return <span key={key}>{render(children)}</span>;
    });
  let body: ReactNode;
  try {
    body = renderNodes(representation.document.nodes);
  } catch {
    body = <p role="alert">{ui("Document preview unavailable")}</p>;
  }
  const image = selected?.page ? pageUrl?.(selected.page) : undefined;
  return (
    <div className="h-full overflow-auto p-4">
      <div className={image ? "grid gap-4 lg:grid-cols-2" : undefined}>
        <article className="min-w-0 text-sm leading-relaxed">{body}</article>
        {image && (
          <div className="relative self-start">
            {/* Source pages require caller cookies; image optimization cannot borrow tenant credentials. */}
            {/* oxlint-disable-next-line next/no-img-element */}
            <img src={image} alt={ui("Original page")} className="w-full" />
            {selected?.bbox && selected.bbox.every(Number.isFinite) && (
              <div
                className="pointer-events-none absolute border-2 border-primary bg-primary/10"
                style={{
                  left: `${selected.bbox[0] * 100}%`,
                  top: `${selected.bbox[1] * 100}%`,
                  width: `${(selected.bbox[2] - selected.bbox[0]) * 100}%`,
                  height: `${(selected.bbox[3] - selected.bbox[1]) * 100}%`,
                }}
              />
            )}
          </div>
        )}
      </div>
    </div>
  );
}

export function DocLangPreview({ content }: { content: string }) {
  const ui = useUiTranslations();
  const [parsed, setParsed] = useState<DocumentRepresentation>();
  const [error, setError] = useState(false);
  useEffect(() => {
    try {
      // DOMParser is browser-only; synchronize the preview after hydration.
      // oxlint-disable-next-line react/set-state-in-effect
      setParsed(parseDocLang(content));
      setError(false);
    } catch {
      setParsed(undefined);
      setError(true);
    }
  }, [content]);
  if (error)
    return (
      <p role="alert" className="p-4 text-sm text-destructive">
        {ui("Document preview unavailable")}
      </p>
    );
  return parsed ? (
    <DocumentPreview representation={parsed} />
  ) : (
    <div className="p-4">{ui("Loading...")}</div>
  );
}
