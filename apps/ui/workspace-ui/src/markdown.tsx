"use client";
import { Markdown, type PluginConfig } from "@pierre/words/react";
import { useEffect, useMemo, useState, type ComponentProps, type ReactNode } from "react";

type CodePlugin = NonNullable<PluginConfig["code"]>;
type MermaidPlugin = NonNullable<PluginConfig["mermaid"]>;

let codePlugin: CodePlugin | null = null;
let codePluginLoading: Promise<CodePlugin> | null = null;
function loadCodePlugin(): Promise<CodePlugin> {
  codePluginLoading ??= Promise.all([
    import("@pierre/words/highlights"),
    import("@pierre/highlights/themes/github-light"),
    import("@pierre/highlights/themes/github-dark"),
  ]).then(([{ createHighlightsPlugin }, light, dark]) => {
    // `light-dark()` follows the `color-scheme` design-system.css sets for each theme.
    codePlugin = createHighlightsPlugin({
      themes: { light: light.default, dark: dark.default },
      defaultColor: "light-dark()",
    });
    return codePlugin;
  });
  return codePluginLoading;
}

let mermaidPlugin: MermaidPlugin | null = null;
let mermaidPluginLoading: Promise<MermaidPlugin> | null = null;
function loadMermaidPlugin(): Promise<MermaidPlugin> {
  mermaidPluginLoading ??= Promise.all([import("@pierre/words/mermaid"), import("pele")]).then(
    ([{ createMermaidPlugin }, pele]) => {
      // Diagrams are agent-written: no links or remote images inside them.
      mermaidPlugin = createMermaidPlugin(pele, { links: false, images: false });
      return mermaidPlugin;
    },
  );
  return mermaidPluginLoading;
}

const ALLOWED_HTML = {
  details: ["open"],
  summary: [],
  kbd: [],
  sub: [],
  sup: [],
  br: [],
} as const;

const MERMAID_FENCE = /^\s*(```|~~~)\s*mermaid\b/im;
const CODE_FENCE = /^\s*(```|~~~)/m;

/** Loads a plugin the first time the text needs it, and re-renders once it arrives. */
function useLazyPlugin<T>(
  needed: boolean,
  current: () => T | null,
  load: () => Promise<T>,
): T | undefined {
  const [plugin, setPlugin] = useState<T | null>(current);
  useEffect(() => {
    if (!needed || plugin) return;
    let live = true;
    load().then((loaded) => live && setPlugin(loaded));
    return () => {
      live = false;
    };
  }, [needed, plugin, load]);
  // Another message may have loaded it already; still pass it only where it is wanted.
  return needed ? (plugin ?? undefined) : undefined;
}

export interface MarkdownRendererProps {
  children: string;
  isAnimating?: boolean;
  enableCodeHighlighting?: boolean;
  skipHtml?: boolean;
  className?: string;
  components?: ComponentProps<typeof Markdown>["components"];
  decorations?: (container: HTMLDivElement | null) => ReactNode;
  onLink?: (href: string) => boolean;
}
/** One streaming Markdown engine and safe HTML policy across every workspace. */
export function MarkdownRenderer({
  children,
  isAnimating = false,
  enableCodeHighlighting = true,
  skipHtml = false,
  className = "",
  components,
  decorations,
  onLink,
}: MarkdownRendererProps) {
  const [container, setContainer] = useState<HTMLDivElement | null>(null);
  const code = useLazyPlugin(
    enableCodeHighlighting && CODE_FENCE.test(children),
    () => codePlugin,
    loadCodePlugin,
  );
  const mermaid = useLazyPlugin(
    MERMAID_FENCE.test(children),
    () => mermaidPlugin,
    loadMermaidPlugin,
  );
  const plugins = useMemo<PluginConfig>(() => ({ code, mermaid }), [code, mermaid]);
  return (
    // Native links emit click for pointer and Enter. This wrapper delegates link
    // navigation; it must not become an additional keyboard stop.
    // eslint-disable-next-line jsx-a11y/click-events-have-key-events, jsx-a11y/no-static-element-interactions
    <div
      ref={setContainer}
      className={`markdown-message ${className}`}
      onClick={(event) => {
        const link = (event.target as Element).closest?.("a");
        if (link && onLink?.(link.getAttribute("href") ?? "")) event.preventDefault();
      }}
    >
      <Markdown
        isAnimating={isAnimating}
        plugins={plugins}
        components={components}
        allowedHtml={skipHtml ? undefined : ALLOWED_HTML}
      >
        {children}
      </Markdown>
      {decorations?.(container)}
    </div>
  );
}
