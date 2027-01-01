import { defineConfig } from "astro/config";
import starlight from "@astrojs/starlight";
import remarkGfm from "remark-gfm";
import starlightOpenAPI, { openAPISidebarGroups } from "starlight-openapi";
import starlightSidebarTopics from "starlight-sidebar-topics";
import starlightLlmsTxt from "starlight-llms-txt";
import starlightLinksValidator from "starlight-links-validator";
import apiSidebarFix from "./plugins/api-sidebar-fix.ts";
import remarkStripRustHiddenLines from "./plugins/remark-strip-rust-hidden-lines.ts";
import remarkMermaidDiagrams from "./plugins/remark-mermaid-diagrams.mjs";
import rehypeBaseLinks from "./plugins/rehype-base-links.ts";
import { BASE, SITE, withBase } from "./site.config.mjs";
import { GALLERY_ROOT, LEGACY_GALLERY_ROOT, galleryCategories } from "./generative-ui-catalog.mjs";
import perPageMarkdown from "./integrations/per-page-markdown.mjs";
import sitemapEnhance from "./integrations/sitemap-enhance.mjs";
import changelogMedia from "./integrations/changelog-media.mjs";
import { fileURLToPath } from "node:url";
import path from "node:path";
import { readdirSync, readFileSync } from "node:fs";
import { ExpressiveCodeTheme } from "@astrojs/starlight/expressive-code";

const __dirname = path.dirname(fileURLToPath(import.meta.url));

// Entry count per product for the changelog sidebar, read from entry
// frontmatter at config time (the content collection is not available here).
const changelogDir = path.join(__dirname, "../../docs/changelog");
const changelogCounts = {};
for (const folder of readdirSync(changelogDir, { withFileTypes: true })) {
  if (!folder.isDirectory()) continue;
  const source = readFileSync(path.join(changelogDir, folder.name, "index.md"), "utf8");
  const products = source.match(/^products: \[([^\]]*)\]/m)?.[1] ?? "";
  for (const product of products.split(",").map((p) => p.trim()).filter(Boolean)) {
    changelogCounts[product] = (changelogCounts[product] ?? 0) + 1;
  }
}
const changelogProduct = (label, id) => ({
  label,
  link: `/changelog/${id}/`,
  badge: { text: String(changelogCounts[id] ?? 0), class: "changelog-count" },
});

// https://astro.build/config
export default defineConfig({
  site: SITE,
  base: BASE,
  trailingSlash: "always",
  // Register remark-gfm explicitly so GFM (tables, etc.) applies to `.mdx`
  // pages too. Starlight auto-adds `@astrojs/mdx` with extendMarkdownConfig,
  // which inherits `markdown.remarkPlugins` — but Astro's default `gfm: true`
  // flag alone does not reach the MDX pipeline, so `.mdx` tables silently
  // render as paragraphs. Listing the plugin here fixes every `.mdx` page.
  markdown: {
    remarkPlugins: [
      remarkGfm,
      // Hide rustdoc `# ` boilerplate lines in Rust blocks. rustdoc hides
      // them; Starlight would otherwise render the `#` prefixes literally.
      remarkStripRustHiddenLines,
      remarkMermaidDiagrams,
    ],
    rehypePlugins: [[rehypeBaseLinks, { base: BASE }]],
  },
  // Astro adds the base to redirect sources but not to their destinations.
  redirects: Object.fromEntries(Object.entries({
    [`${LEGACY_GALLERY_ROOT}/`]: `${GALLERY_ROOT}/`,
    // Retired Docker execution paths now point to the supported sandbox options.
    "/capabilities/docker/": "/features/sandbox-templates/",
    "/capabilities/container-sandbox/": "/features/sandbox-templates/",
    "/integrations/container-sandbox/": "/features/sandbox-templates/",
    // subagents and agent_handoff folded into spawn_agents (2026-11-25).
    "/capabilities/sub-agents/": "/capabilities/spawn-agents/",
    "/capabilities/agent-handoff/": "/capabilities/spawn-agents/",
    // virtual_bash capability renamed to bashkit_shell
    "/capabilities/virtual-bash/": "/capabilities/bashkit-shell/",
    // tools_in_shell capability renamed to shell_code_mode
    "/capabilities/tools-in-shell/": "/capabilities/shell-code-mode/",
    // generic-tool-search page renamed to tool-search
    "/capabilities/generic-tool-search/": "/capabilities/tool-search/",
    // gpt_image_gen capability renamed to image_generation
    "/capabilities/openai-image-generation/": "/capabilities/image-generation/",
    // Application users now enter through the Framework section. Keep the
    // former runtime, migration, and embedding routes durable for inbound links.
    "/features/runtime/": "/framework/custom-backends/",
    // The public demo instance was retired (2026-12-19); old links land on the chooser.
    "/getting-started/cloud/": "/getting-started/introduction/",
    "/framework/runtime-compatibility/": "/framework/custom-backends/",
    "/advanced/embedding-everruns/": "/framework/custom-backends/",
    "/framework/direct-classification/": "/framework/direct-model-calls/",
    // Built-in harnesses became four code presets (2026-12-18): retired pages
    // point at the preset that replaced them.
    "/built-ins/harnesses/bashkit-worker/": "/built-ins/harnesses/worker/",
    "/built-ins/harnesses/sandbox-worker/": "/built-ins/harnesses/coding/",
    "/built-ins/harnesses/worker-base/": "/built-ins/harnesses/worker/",
    "/built-ins/harnesses/generic/": "/built-ins/harnesses/worker/",
    "/built-ins/harnesses/data-analyst/": "/built-ins/harnesses/worker/",
    // The Bashkit ecosystem overview was folded into the capability page.
    "/ecosystem/bashkit/": "/capabilities/bashkit-shell/",
    // Duplicate pages consolidated: each removed slug points at the page that
    // now holds its content. Keep these durable for inbound links.
    "/explanation/concepts/": "/getting-started/concepts/",
    "/getting-started/architecture/": "/explanation/architecture/",
    "/features/skills-registry/": "/features/skills/",
    "/features/agent-instructions/": "/capabilities/agent-instructions/",
    "/features/endpoints/": "/features/channels/",
    // Agent versions were retired: entity history and restore replace them.
    "/features/agent-versions/": "/features/change-history/",
    "/capabilities/auto-tool-search/": "/capabilities/tool-search/",
    "/capabilities/openai-tool-search/": "/capabilities/tool-search/",
    "/capabilities/claude-tool-search/": "/capabilities/tool-search/",
    "/integrations/daytona/": "/capabilities/daytona/",
    "/integrations/e2b/": "/features/sandbox-templates/",
    "/capabilities/e2b/": "/features/sandbox-templates/",
    "/integrations/boxd/": "/features/sandbox-templates/",
    "/integrations/modal/": "/features/sandbox-templates/",
    "/integrations/browserless/": "/capabilities/browserless/",
    "/framework/supported-providers/": "/framework/models-and-providers/",
    "/framework/custom-providers/": "/framework/models-and-providers/",
    "/framework/model-catalogs/": "/framework/models-and-providers/",
    "/framework/credentials/": "/framework/models-and-providers/",
    "/framework/direct-decisions/": "/framework/direct-model-calls/",
    "/framework/tools-and-macros/": "/framework/agents/",
    "/framework/session-history/": "/framework/sessions/",
    "/framework/persistence/": "/framework/sessions/",
    "/framework/canonical-events/": "/framework/events-and-cancellation/",
    "/framework/workspace-security/": "/framework/workspaces-and-environments/",
    "/how-to/consume-events-via-sse/": "/how-to/stream-events/",
    "/how-to/publish-a-skill-to-the-registry/": "/how-to/package-a-skill/",
    "/how-to/migrate-to-0-18/": "/framework/upgrade-notes/",
    "/advanced/agent-blueprints/": "/framework/agent-blueprints/",
    "/advanced/read-tools/": "/built-ins/read-tools/",
    "/advanced/request-signing/": "/features/request-signing/",
    // Request signing is a feature site owners read about, not only an ops task.
    "/sre/request-signing/": "/features/request-signing/",
    // The memory model design note moved to knowledge/; the shipped
    // behavior it describes is on the memory scopes page.
    "/advanced/memory-model/": "/features/memory-scopes/",
    "/advanced/command-path/": "/explanation/command-path/",
    // agentd documentation consolidated under /agentd/.
    "/getting-started/agentd/": "/agentd/quickstart/",
    "/reference/agentd-api/": "/agentd/api/",
    "/sre/agentd/": "/agentd/operations/",
    // Removed or renamed pages that still draw visits (404s in analytics).
    "/api/overview/": "/api/",
    "/features/event-reference/": "/event-reference/",
    "/tutorials/run-an-agent-from-a-notebook/": "/tutorials/run-an-agent/",
    "/features/apps/": "/features/applications/",
    "/features/environments/": "/features/sandbox-templates/",
    "/reference/cli/knowledge-bases/": "/reference/cli/knowledge/",
    "/reference/cli/knowledge-indexes/": "/reference/cli/knowledge/",
    "/reference/cli/virtual-users/": "/reference/cli/actors/",
    "/changelog/2026-10-30-everruns-0-50-0/": "/changelog/2026-10-31-everruns-0-50-1/",
    "/changelog/2026-10-12-cancel-targets-its-own-turn/": "/changelog/2026-10-12-sessions-run-as-actors/",
    "/changelog/2026-10-12-cancelled-turns-no-longer-strand/": "/changelog/2026-10-12-sessions-run-as-actors/",
    "/changelog/2026-10-12-turns-survive-control-plane-failures/": "/changelog/2026-10-12-sessions-run-as-actors/",
    // Removed features: send old links to the page that explains the removal,
    // or to the nearest section, rather than to the 404 page.
    "/proposals/parallel-execution-1m/": "/explanation/architecture/",
    "/proposals/subagent-architecture-analysis/": "/explanation/architecture/",
    "/framework/scalable-engines/": "/framework/custom-backends/",
    "/framework/serve/": "/framework/deployment/",
    "/framework/serve-agentcore/": "/framework/deployment/",
    "/framework/serve-tutorial/": "/framework/deployment/",
    "/framework/serve-celld/": "/framework/deployment/",
    "/capabilities/deno/": "/changelog/2026-10-16-remove-deno-deploy/",
    "/integrations/deno/": "/changelog/2026-10-16-remove-deno-deploy/",
    "/integrations/cursor/": "/changelog/2026-12-27-cursor-integration-removed/",
    "/integrations/sprites/": "/changelog/2026-11-12-built-in-integrations/",
    "/capabilities/fake-aws/": "/capabilities/",
    "/capabilities/fake-crm/": "/capabilities/",
    "/capabilities/fake-warehouse/": "/capabilities/",
    "/reference/cli/reports/": "/reference/cli/",
    "/reference/cli/payments/": "/reference/cli/",
    "/changelog/2026-10-02-serve-celld-durable-hosting/": "/framework/deployment/",
    "/changelog/2026-10-16-docs-muted-applicability/": "/changelog/",
    "/changelog/2026-10-16-durable-object-native-execution/": "/changelog/",
    // The Cloud product tag and its cloud-only entries were removed with the
    // demo instance (2026-12-19); their URLs were shared and indexed.
    "/changelog/cloud/": "/changelog/",
    ...Object.fromEntries([
      "2026-08-27-everruns-id-sign-up-page",
      "2026-09-14-cloud-faster-page-navigation",
      "2026-09-15-cloud-built-in-model-provider",
      "2026-09-22-cloud-sign-in-failure-recovery",
      "2026-10-09-cloud-agent-discovery-routes",
      "2026-10-10-cloud-usage-tab-credit",
      "2026-10-10-cloud-verify-email-resend-fix",
      "2026-10-28-passkeys-and-account-hub",
      "2026-11-02-email-updates-subscription",
    ].map((slug) => [`/changelog/${slug}/`, "/changelog/"])),
  }).map(([from, to]) => [from, withBase(to)])),
  // Screenshots are mostly text. Astro's default WebP quality (80) smears
  // small type and colored UI text, so encode at 92 with smart chroma
  // subsampling. Changelog screenshots are captured at 2x, so they stay sharp
  // on high-density screens. See knowledge/docs/changelog.md.
  image: {
    service: {
      entrypoint: "astro/assets/services/sharp",
      config: { webp: { quality: 92, smartSubsample: true } },
    },
  },
  vite: {
    resolve: {
      // Enable Starlight component imports from symlinked docs/ directory
      alias: [
        {
          find: /^@astrojs\/starlight\/components$/,
          // Resolve through the package's exports so a moved entry file
          // (0.42 relocated it under dist/) cannot silently break the alias.
          replacement: fileURLToPath(
            import.meta.resolve("@astrojs/starlight/components")
          ),
        },
        {
          find: /^@docs-components\/(.*)$/,
          replacement: `${path.resolve(__dirname, "src/components")}/$1`,
        },
      ],
    },
  },
  integrations: [
    starlight({
      expressiveCode: {
        // Code blocks are dark in both themes (design handoff: #0A0A0A with
        // Slate syntax colors), so one theme and no light/dark switch.
        themes: [ExpressiveCodeTheme.fromJSONString(readFileSync(path.join(__dirname, "src/code-theme.json"), "utf8"))],
        useStarlightDarkModeSwitch: false,
        useStarlightUiThemeColors: false,
        styleOverrides: {
          borderRadius: "0px",
          borderColor: "hsl(0 0% 100% / 0.1)",
          codeBackground: "#0a0a0a",
          codeFontFamily: "var(--font-mono)",
          codeFontSize: "13px",
          codeLineHeight: "20px",
          codePaddingBlock: "16px",
          codePaddingInline: "16px",
          uiFontFamily: "var(--font-mono)",
          frames: {
            shadowColor: "transparent",
            frameBoxShadowCssValue: "none",
            editorBackground: "#0a0a0a",
            editorTabBarBackground: "#0a0a0a",
            editorActiveTabBackground: "#0a0a0a",
            editorActiveTabForeground: "hsl(0 0% 62%)",
            editorActiveTabBorderColor: "transparent",
            editorActiveTabIndicatorTopColor: "transparent",
            editorActiveTabIndicatorBottomColor: "transparent",
            editorTabBarBorderBottomColor: "hsl(0 0% 100% / 0.1)",
            terminalBackground: "#0a0a0a",
            terminalTitlebarBackground: "#0a0a0a",
            terminalTitlebarForeground: "hsl(0 0% 62%)",
            terminalTitlebarDotsOpacity: "0",
            terminalTitlebarBorderBottomColor: "hsl(0 0% 100% / 0.1)",
            inlineButtonForeground: "hsl(0 0% 62%)",
            inlineButtonBorder: "transparent",
            tooltipSuccessBackground: "hsl(158 64% 32%)",
          },
        },
        // Wrap long lines instead of scrolling sideways; wrapped lines keep
        // their indentation. Plain-text blocks hold ASCII trees and tables,
        // which wrapping would break, so they keep horizontal scroll.
        defaultProps: {
          wrap: true,
          preserveIndent: true,
          overridesByLang: { "text,txt,plaintext,ansi": { wrap: false } },
        },
      },
      title: "Everruns",
      description:
        "Build in-process agents with the Everruns Framework or deploy and operate the durable Everruns Platform.",
      routeMiddleware: "./src/routeData.ts",
      logo: {
        src: "./src/assets/logo.svg",
        alt: "Everruns",
      },
      favicon: "/favicon.svg",
      head: [
        {
          tag: "script",
          attrs: { async: true, src: "https://www.googletagmanager.com/gtag/js?id=AW-18025687982" },
        },
        { tag: "script", content: readFileSync(new URL("./src/google-tag.js", import.meta.url), "utf8") },
        {
          tag: "meta",
          attrs: {
            name: "msvalidate.01",
            content: "CA0AE96A84D6EB1E18A00BA8F0F8C70A",
          },
        },
        {
          tag: "meta",
          attrs: {
            name: "google-site-verification",
            content: "xzTq83UYKYRkoPnxWzaF5uS1gJ6wVoY_cP5oEBRe9IM",
          },
        },
        // Twitter / Open Graph social card
        {
          tag: "meta",
          attrs: { name: "twitter:card", content: "summary_large_image" },
        },
        {
          tag: "meta",
          attrs: { name: "twitter:site", content: "@everrunshq" },
        },
        {
          tag: "meta",
          attrs: {
            property: "og:image",
            content: `${SITE}${BASE}/og-image.png`,
          },
        },
        {
          tag: "meta",
          attrs: { property: "og:image:width", content: "1200" },
        },
        {
          tag: "meta",
          attrs: { property: "og:image:height", content: "630" },
        },
        {
          tag: "meta",
          attrs: { property: "og:image:alt", content: "Everruns — Durable Agentic Harness Engine" },
        },
      ],
      social: [
        { icon: "github", label: "GitHub", href: "https://github.com/everruns/everruns" },
      ],
      // One search box for everruns.com: the landing site publishes its own
      // Pagefind index at /pagefind/ (everruns/landing
      // scripts/build-search-index.mjs), merged here with the docs index.
      // Absolute, so PR previews on workers.dev search it too. The landing
      // index has a few dozen product pages against ~1,000 docs pages, so it is
      // weighted up to keep a product's own page above its changelog entries.
      pagefind: {
        mergeIndex: [
          { bundlePath: `${SITE}/pagefind/`, baseUrl: `${SITE}/`, indexWeight: 2 },
        ],
      },
      components: {
        Head: "./src/components/Head.astro",
        Header: "./src/components/Header.astro",
        Search: "./src/components/Search.astro",
        Footer: "./src/components/Footer.astro",
        TableOfContents: "./src/components/TableOfContents.astro",
        PageFrame: "./src/components/PageFrame.astro",
        TwoColumnContent: "./src/components/TwoColumnContent.astro",
        Pagination: "./src/components/Pagination.astro",
        PageSidebar: "./src/components/PageSidebar.astro",
        MobileTableOfContents: "./src/components/MobileTableOfContents.astro",
        PageTitle: "./src/components/PageTitle.astro",
      },
      customCss: ["./src/styles/slate.css", "./src/styles/docs-layout.css", "./src/styles/custom.css"],
      plugins: [
        starlightOpenAPI([
          {
            base: "api",
            label: "API Reference",
            schema: "../../docs/api/openapi.json",
          },
        ]),
        starlightSidebarTopics(
          // Tracks: Start here (choose Framework, agentd, or self-hosted
          // Platform), Framework, agentd, Platform, Reference (catalogs and
          // API), and Changelog.
          // Each page belongs to one topic only.
          [
            {
              label: "Start here",
              link: "/getting-started/introduction/",
              icon: "open-book",
              items: [
                {
                  label: "Start here",
                  items: [
                    { label: "Choose how you run Everruns", slug: "getting-started/introduction" },
                    { label: "Self-hosted: on your machine", slug: "getting-started/run-locally" },
                    { label: "Self-hosted: one process", slug: "getting-started/everruns-serve" },
                    { label: "Self-hosted: Docker Compose", slug: "getting-started/docker-compose" },
                    { label: "Self-hosted: Kubernetes", slug: "getting-started/kubernetes" },
                    { label: "Concepts", slug: "getting-started/concepts" },
                    { label: "Use in AI Tools", slug: "getting-started/use-in-ai-tools" },
                  ],
                },
                {
                  label: "Tutorials",
                  items: [
                    { label: "Run an Agent", slug: "tutorials/run-an-agent" },
                    { label: "Build your first agent", slug: "tutorials/building-agents-using-sdk" },
                  ],
                },
              ],
            },
            {
              label: "Framework",
              link: "/framework/",
              icon: "rocket",
              items: [
                {
                  label: "Start",
                  items: [
                    { label: "Overview", slug: "framework" },
                    { label: "Quickstart", slug: "framework/quickstart" },
                    { label: "Architecture", slug: "framework/architecture" },
                    { label: "Integrations", slug: "framework/integrations" },
                    { label: "Upgrade Notes", slug: "framework/upgrade-notes" },
                  ],
                },
                {
                  label: "Core APIs",
                  collapsed: true,
                  items: [
                    { label: "Agents and Tools", slug: "framework/agents" },
                    { label: "File-based Agents", slug: "how-to/define-agents-as-files" },
                    { label: "Agent Format Reference", slug: "reference/agent-package" },
                    { label: "Models and Providers", slug: "framework/models-and-providers" },
                    { label: "Direct Calls and Decisions", slug: "framework/direct-model-calls" },
                    { label: "Typed Extractions", slug: "framework/extractions" },
                    { label: "Batch Model Requests", slug: "framework/batch-model-requests" },
                    { label: "Sessions", slug: "framework/sessions" },
                    { label: "Events and Cancellation", slug: "framework/events-and-cancellation" },
                    { label: "Observability", slug: "framework/observability" },
                    { label: "Workspaces and Environments", slug: "framework/workspaces-and-environments" },
                    { label: "Lifecycle Hooks", slug: "framework/lifecycle-hooks" },
                    { label: "Answer Agent Questions", slug: "framework/ask-user" },
                    { label: "Session Work and Wakes", slug: "framework/background-work" },
                    { label: "Coordinator Agents", slug: "framework/coordination" },
                  ],
                },
                {
                  label: "Extend",
                  collapsed: true,
                  items: [
                    { label: "Advanced Capabilities", slug: "framework/advanced-capabilities" },
                    { label: "Capability Integrations", slug: "framework/capability-integrations" },
                    { label: "Application Services", slug: "framework/service-integrations" },
                    { label: "GitHub Tools", slug: "framework/github" },
                    { label: "MCP Authentication", slug: "framework/mcp-authentication" },
                    { label: "Code Mode with MCP", slug: "framework/code-mode" },
                    { label: "Python Code Mode", slug: "framework/python-code-mode" },
                    { label: "Choosing Execution Options", slug: "framework/execution-options" },
                    { label: "Slack Services", slug: "framework/slack-services" },
                    { label: "Native Services", slug: "framework/native-services" },
                    { label: "Data Services", slug: "framework/data-services" },
                    { label: "Event Triggers", slug: "framework/event-triggers" },
                    { label: "Evaluation and Traces", slug: "framework/evaluation-and-traces" },
                    { label: "Portable vs Hosted", slug: "framework/capability-boundaries" },
                    { label: "Agent Blueprints", slug: "framework/agent-blueprints" },
                    { label: "Host Services", slug: "framework/host-services" },
                    { label: "Session Controls", slug: "framework/session-controls" },
                    { label: "Attach to a Running Session", slug: "framework/attach-control" },
                    { label: "Custom Backends", slug: "framework/custom-backends" },
                    { label: "Testing and Simulation", slug: "framework/testing-and-simulation" },
                  ],
                },
                {
                  // Ways to put a Framework agent behind a protocol or a host.
                  label: "Expose and deploy",
                  collapsed: true,
                  items: [
                    { label: "Deploy a Framework App", slug: "framework/deployment" },
                    { label: "Move to Platform or Cloud", slug: "framework/moving-to-platform" },
                    { label: "Serve ACP", slug: "framework/acp" },
                    { label: "Serve AG-UI", slug: "framework/ag-ui" },
                    { label: "A2A", slug: "framework/a2a" },
                    { label: "Build a Voice Agent", slug: "framework/voice" },
                    { label: "Pluggable Session Hosting", slug: "framework/hosting" },
                    { label: "Durable Object Reference", slug: "framework/durable-objects" },
                  ],
                },
                {
                  label: "Examples",
                  collapsed: true,
                  items: [
                    { label: "Overview", slug: "framework/examples" },
                    { label: "Support Agent", slug: "framework/examples/support-agent" },
                    { label: "Custom Data Agent Worker", slug: "framework/examples/custom-data-agent" },
                    { label: "Everruns Support Agent", slug: "framework/examples/everruns-support-agent" },
                    { label: "Coding Review Agent", slug: "framework/examples/coding-review-agent" },
                    { label: "Research Agent", slug: "framework/examples/research-agent" },
                    { label: "Incident Commander Agent", slug: "framework/examples/incident-commander-agent" },
                    { label: "Personal Agent", slug: "framework/examples/personal-agent" },
                    { label: "Bashkit Repo Agent", slug: "framework/examples/bashkit-repo-agent" },
                    { label: "Host Shell Agent", slug: "framework/examples/host-shell-agent" },
                    { label: "Foreman", slug: "framework/examples/foreman-agent" },
                    { label: "Durable Chat on Cloudflare", slug: "framework/examples/durable-chat" },
                  ],
                },
              ],
            },
            {
              label: "agentd",
              link: "/agentd/",
              icon: "setting",
              items: [
                {
                  label: "Start",
                  items: [
                    { label: "Overview", slug: "agentd" },
                    { label: "Quickstart", slug: "agentd/quickstart" },
                    { label: "Production & HA", slug: "agentd/production" },
                  ],
                },
                {
                  label: "Reference & Operations",
                  items: [
                    { label: "HTTP API", slug: "agentd/api" },
                    { label: "Guarantees & Operations", slug: "agentd/operations" },
                    { label: "File service (fsd)", slug: "agentd/fsd" },
                  ],
                },
                {
                  label: "Examples",
                  items: [
                    { label: "Overview", slug: "agentd/examples" },
                    { label: "Multi-tenant Controller", slug: "agentd/examples/controller" },
                    { label: "Client-side Tools", slug: "agentd/examples/client-tools" },
                    { label: "Custom Rust Binary", slug: "agentd/examples/custom-binary" },
                  ],
                },
              ],
            },
            {
              // Everything a self-hosted Platform offers,
              // plus what only a self-hosted operator needs (Operations).
              label: "Platform",
              link: "/explanation/architecture/",
              icon: "laptop",
              // The former "Advanced" group is dissolved: its remaining pages
              // keep their /advanced/ URLs (code links to /advanced/id-schema/)
              // but sit in the group that matches what they are.
              items: [
                {
                  label: "Overview",
                  items: [
                    { label: "Architecture", slug: "explanation/architecture" },
                    { label: "Physical Architecture", slug: "advanced/physical-architecture" },
                    { label: "How Everruns differs", slug: "explanation/how-everruns-differs" },
                  ],
                },
                {
                  label: "Features",
                  collapsed: true,
                  items: [
                    { autogenerate: { directory: "features" } },
                    { slug: "advanced/budgets" },
                    { slug: "advanced/network-access" },
                  ],
                },
                {
                  label: "How-to guides",
                  collapsed: true,
                  items: [{ autogenerate: { directory: "how-to" } }],
                },
                {
                  label: "Explanation",
                  collapsed: true,
                  items: [
                    { slug: "explanation" },
                    { slug: "explanation/agentic-loop" },
                    { slug: "explanation/durable-execution" },
                    { slug: "explanation/events" },
                    { slug: "explanation/command-path" },
                    { slug: "advanced/compaction" },
                    { slug: "advanced/tool-output-pipeline" },
                  ],
                },
                {
                  label: "Operations (self-hosted)",
                  collapsed: true,
                  items: [
                    { label: "Environment Variables", slug: "sre/environment-variables" },
                    { label: "Admin Container", slug: "sre/admin-container" },
                    { label: "System Doctor", slug: "sre/system-doctor" },
                    { label: "Custom Agent Workers", slug: "how-to/custom-agent-workers" },
                    { label: "Cloudflare Agent", slug: "how-to/cloudflare-agent" },
                    {
                      label: "Runbooks",
                      items: [{ autogenerate: { directory: "sre/runbooks" } }],
                    },
                  ],
                },
              ],
            },
            {
              label: "Reference",
              link: "/api/",
              icon: "information",
              id: "reference",
              items: [
                {
                  label: "Generative UI",
                  collapsed: true,
                  items: [
                    { label: "Overview", slug: GALLERY_ROOT.slice(1) },
                    ...galleryCategories.map(({ group, slug }) => ({ label: group, slug: `${GALLERY_ROOT.slice(1)}/${slug}` })),
                  ],
                },
                { label: "Event Reference", slug: "event-reference" },
                // Generated from crates/contracts/src/error_codes.rs.
                { label: "Error Codes", slug: "reference/errors" },
                { label: "ID Schema", slug: "advanced/id-schema" },
                {
                  // Slate, the UI design system: knowledge/ui/design-system.md.
                  label: "Design System",
                  collapsed: true,
                  items: [
                    { label: "Overview", slug: "design-system" },
                    { label: "Foundations", slug: "design-system/foundations" },
                    { label: "Components", slug: "design-system/components" },
                    { label: "Page Layouts", slug: "design-system/layouts" },
                    { label: "Icons and Brand", slug: "design-system/icons" },
                    { label: "Writing", slug: "design-system/writing" },
                  ],
                },
                {
                  // Generated from the everruns binary; see crates/cli/src/reference.rs.
                  label: "CLI Commands",
                  collapsed: true,
                  items: [{ autogenerate: { directory: "reference/cli" } }],
                },
                {
                  label: "Harnesses",
                  collapsed: true,
                  items: [
                    { label: "Overview", slug: "built-ins" },
                    { autogenerate: { directory: "built-ins/harnesses" } },
                  ],
                },
                {
                  label: "Capabilities",
                  collapsed: true,
                  // Grouped to mirror the category taxonomy in
                  // docs/capabilities/index.md. Keep the two in sync when
                  // adding or recategorizing a capability. Dev-grade-only
                  // capabilities live in "Experimental (dev grade)" below.
                  items: [
                    { label: "Overview", slug: "capabilities" },
                    {
                      label: "Core",
                      collapsed: true,
                      items: [
                        { label: "File System", slug: "capabilities/file-system" },
                        { label: "Read Tools", slug: "built-ins/read-tools" },
                        { label: "Bashkit Shell", slug: "capabilities/bashkit-shell" },
                        { label: "Shell Code Mode", slug: "capabilities/shell-code-mode" },
                        { label: "Python Code Mode", slug: "capabilities/python-code-mode" },
                        { label: "Host Shell", slug: "capabilities/host-shell" },
                        { label: "Session", slug: "capabilities/session" },
                        { label: "Automatic session titles", slug: "capabilities/automatic-session-titles" },
                        { label: "Session Storage", slug: "capabilities/session-storage" },
                        { label: "Web Fetch", slug: "capabilities/web-fetch" },
                        { label: "Web Search", slug: "capabilities/web-search" },
                        { label: "Current Time", slug: "capabilities/current-time" },
                        { label: "Message Metadata", slug: "capabilities/message-metadata" },
                        { label: "Ask User", slug: "capabilities/ask-user" },
                        { label: "Task Management", slug: "capabilities/task-management" },
                        { label: "Schedules", slug: "capabilities/session-schedules" },
                        {
                          label: "Auto-Continue After Usage Limit",
                          slug: "capabilities/usage-limit-auto-continue",
                        },
                        { label: "Spawn agents", slug: "capabilities/spawn-agents" },
                        { label: "Threads", slug: "capabilities/threads" },
                        { label: "Coordinator", slug: "capabilities/coordinator" },
                        { label: "Sibling communication", slug: "capabilities/sibling-communication" },
                        { label: "AGENTS.md", slug: "capabilities/agent-instructions" },
                        { label: "Agent Skills", slug: "capabilities/agent-skills" },
                      ],
                    },
                    {
                      label: "Sandboxes",
                      collapsed: true,
                      items: [
                        { label: "Sandbox Fleet", slug: "capabilities/sandbox-fleet" },
                        { label: "Daytona", slug: "capabilities/daytona" },
                      ],
                    },
                    {
                      label: "Code",
                      collapsed: true,
                      items: [{ label: "Code Navigation", slug: "capabilities/code-navigation" }],
                    },
                    {
                      label: "Browser",
                      collapsed: true,
                      items: [{ label: "Browserless", slug: "capabilities/browserless" }],
                    },
                    {
                      label: "Data",
                      collapsed: true,
                      items: [
                        { label: "SQL Database", slug: "capabilities/sql-database" },
                        { label: "Retrieval Citations", slug: "capabilities/citation-retrieval" },
                        { label: "Citation Verification", slug: "capabilities/citation-verification" },
                        { label: "Web Citations", slug: "capabilities/citation-web" },
                        { label: "Memory", slug: "capabilities/memory" },
                        { label: "Knowledge", slug: "capabilities/knowledge" },
                        { label: "Data Knowledge", slug: "capabilities/data-knowledge" },
                      ],
                    },
                    {
                      label: "Media",
                      collapsed: true,
                      items: [
                        { label: "Image Generation", slug: "capabilities/image-generation" },
                        { label: "Video Generation", slug: "capabilities/video-generation" },
                      ],
                    },
                    {
                      label: "Tools",
                      collapsed: true,
                      items: [
                        { label: "OpenAI Server Tools", slug: "capabilities/openai-server-tools" },
                        { label: "OpenRouter Server Tools", slug: "capabilities/openrouter-server-tools" },
                      ],
                    },
                    {
                      label: "Integrations",
                      collapsed: true,
                      items: [
                        { label: "GitHub", slug: "capabilities/github" },
                        { label: "GitHub Scout", slug: "capabilities/github-scout" },
                        { label: "Repositories", slug: "capabilities/repositories" },
                        { label: "Slack actions", slug: "capabilities/slack" },
                        { label: "User MCP Servers", slug: "capabilities/user-mcp-servers" },
                        { label: "Self-Setup", slug: "capabilities/self-setup" },
                        { label: "Personal Browser", slug: "capabilities/personal-browser" },
                        { label: "Plugins", slug: "capabilities/plugins" },
                        { label: "Poppy Personal Agent", slug: "capabilities/poppy-personal-agent" },
                      ],
                    },
                    {
                      label: "Platform",
                      collapsed: true,
                      items: [{ label: "Platform", slug: "capabilities/platform" }],
                    },
                    {
                      label: "Optimization",
                      collapsed: true,
                      items: [
                        { label: "Infinity Context", slug: "capabilities/infinity-context" },
                        { label: "Tool Search", slug: "capabilities/tool-search" },
                        { label: "Native Async Tools", slug: "capabilities/native-async-tools" },
                        { label: "Budgeting", slug: "capabilities/budgeting" },
                        { label: "Self-Budget", slug: "capabilities/self-budget" },
                        { label: "Parallel Tool Calls", slug: "capabilities/parallel-tool-calls" },
                        { label: "Prompt Caching", slug: "capabilities/prompt-caching" },
                        { label: "Completion Requirements", slug: "capabilities/completion-requirements" },
                        { label: "Gemini Stateless", slug: "capabilities/gemini-stateless" },
                        { label: "Claude Message Threads", slug: "capabilities/claude-message-threads" },
                      ],
                    },
                    {
                      label: "Safety",
                      collapsed: true,
                      items: [
                        { label: "Guardrails", slug: "capabilities/guardrails" },
                        { label: "Permissions", slug: "capabilities/permissions" },
                        { label: "Roles", slug: "capabilities/roles" },
                        { label: "Tool Approval", slug: "capabilities/tool-approval" },
                        { label: "Dry Run", slug: "capabilities/dry-run" },
                        { label: "Prompt Canary Guardrail", slug: "capabilities/prompt-canary-guardrail" },
                        { label: "Tool Call Repair", slug: "capabilities/tool-call-repair" },
                        { label: "Output Truncation", slug: "capabilities/output-truncation" },
                        { label: "Soft Approval", slug: "capabilities/soft-approval" },
                        { label: "Tool Loop Detection", slug: "capabilities/loop-detection" },
                      ],
                    },
                    {
                      label: "Automation",
                      collapsed: true,
                      items: [
                        { label: "User Hooks", slug: "capabilities/user-hooks" },
                      ],
                    },
                  ],
                },
                {
                  label: "Integrations",
                  collapsed: true,
                  // Grouped to mirror the category taxonomy in
                  // docs/integrations/index.md. Keep the two in sync when adding
                  // or recategorizing an integration. Vendors with a capability
                  // page (Daytona, Browserless) are listed under
                  // Capabilities only; the overview links to them. Sidebar
                  // glyphs for each entry live in src/styles/custom.css, keyed
                  // by href.
                  items: [
                    { label: "Overview", slug: "integrations" },
                    { label: "Messaging", items: [{ label: "Slack", slug: "integrations/slack" }, { label: "Discord", slug: "integrations/discord" }] },
                    {
                      label: "Agent protocols",
                      items: [{ label: "AG-UI", slug: "integrations/ag-ui" }],
                    },
                    {
                      label: "Sandboxes & execution",
                      items: [
                      ],
                    },
                    {
                      label: "Browser & web",
                      items: [
                        { label: "Cloudflare Web Search", slug: "integrations/cloudflare-web-search" },
                      ],
                    },
                    {
                      label: "Credentials",
                      items: [
                        { label: "Secure MCP Credentials", slug: "integrations/mcp-credentials" },
                      ],
                    },
                    {
                      label: "Providers",
                      items: [{ autogenerate: { directory: "providers" } }],
                    },
                    {
                      label: "Observability",
                      items: [{ autogenerate: { directory: "observability" } }],
                    },
                  ],
                },
                {
                  // Capabilities and integrations registered only at the
                  // development deployment grade (`experimental_only: true` in
                  // their crate's plugin list), so never on a production-grade deployment.
                  label: "Experimental (dev grade)",
                  collapsed: true,
                  items: [
                    { label: "A2A Agent Delegation", slug: "capabilities/a2a-agent-delegation" },
                    { label: "AgentID Sign-In", slug: "integrations/agentid" },
                    { label: "ARD", slug: "integrations/ard" },
                    { label: "Brave Search", slug: "integrations/brave-search" },
                    { label: "Browser Use", slug: "capabilities/browser-use" },
                    { label: "Computer Use", slug: "capabilities/computer-use" },
                    { label: "DuckDuckGo", slug: "integrations/duckduckgo" },
                    { label: "Parallel", slug: "integrations/parallel" },
                    { label: "TypeSafe", slug: "integrations/typesafe" },
                  ],
                },
                ...openAPISidebarGroups,
              ],
            },
            {
              // Dated entries live in docs/changelog/<date>-<slug>/ and are
              // listed by the page itself, not the sidebar; the topics option
              // below assigns every /changelog/ page to this tab.
              label: "Changelog",
              link: "/changelog/",
              icon: "list-format",
              id: "changelog",
              items: [
                { label: "All changes", link: "/changelog/" },
                {
                  label: "By product",
                  items: [
                    changelogProduct("Platform", "platform"),
                    changelogProduct("Framework", "framework"),
                    changelogProduct("SDK", "sdk"),
                    changelogProduct("CLI", "cli"),
                    changelogProduct("Yolop", "yolop"),
                    changelogProduct("Mira", "mira"),
                    changelogProduct("Bashkit", "bashkit"),
                  ],
                },
                { label: "Feeds", slug: "changelog/feeds" },
              ],
            },
          ],
          {
            exclude: ["/", "/api/**"],
            // Retired capability pages kept for inbound links, unlisted in the
            // sidebar but still shown under the Reference tab.
            topics: {
              reference: [
                "/capabilities/platform-management",
                "/capabilities/knowledge-base",
                "/capabilities/knowledge-index",
              ],
              changelog: ["/changelog/**"],
            },
          },
        ),
        apiSidebarFix(),
        // Generate /llms.txt, /llms-full.txt, /llms-small.txt and the
        // per-topic /_llms-txt/<slug>.txt sets so AI tools can ingest the docs
        // as clean Markdown. Pairs with the "Read the docs as text" section of
        // the "Use in AI Tools" guide and the AI-crawler allowlist in
        // robots.txt. Requirements live in knowledge/ui/documentation.md.
        starlightLlmsTxt({
          projectName: "Everruns",
          description:
            "Everruns is a durable agentic harness engine built on Rust. " +
            "These docs cover deploying and operating the Platform, and " +
            "building agents with the Framework, SDKs, and REST API.",
          // Answers the first question a reader of llms.txt has: which of the
          // three ways to run Everruns am I looking at? Mirrors the "Choose how
          // you run Everruns" table in the repository README — keep the two in
          // sync. llmstxt.org allows no headings here, so this is prose only.
          details: [
            "Everruns is used in three ways, in increasing order of what it operates for you:",
            "",
            `- **Framework**: embed Everruns in a Rust application with the \`everruns\` crate. You own the process, deployment, integrations, and data path. Start at <${SITE}${BASE}/framework/quickstart/>.`,
            `- **agentd**: run the standalone durable agent runtime as the backend for your own app (push agents and keys, run labeled sessions, read one stream, scale to Raft shards and S3). Start at <${SITE}${BASE}/agentd/>.`,
            `- **Self-hosted platform**: run the shared runtime in infrastructure you manage when you need a control plane, API server, agentd data plane, PostgreSQL, UI, and durable execution. Start at <${SITE}${BASE}/getting-started/run-locally/> on your machine (\`everruns docker up\`), <${SITE}${BASE}/getting-started/docker-compose/> on a server, or <${SITE}${BASE}/getting-started/kubernetes/> with the Helm chart.`,
            "",
            "The documentation sets below are organised the same way, so a reader with a narrow question can take one set instead of the complete text. Every page in them carries a `Source:` line with its canonical URL; cite that rather than the text file.",
            "",
            "The sets contain prose documentation only. The REST API is not among them: take its shapes from the OpenAPI schema linked under Optional.",
          ].join("\n"),
          // Per-topic subsets, served at /_llms-txt/<slug>.txt. The plugin
          // derives no page index from the sidebar, so without these llms.txt
          // offers nothing but the two whole-site dumps — and the complete text
          // is ~250k tokens, more than most readers want for one question.
          // Mirrors the sidebar topics above, split along their groups; keep
          // the two in sync.
          customSets: [
            {
              label: "Start here",
              description:
                "choose between the Framework, agentd, and a self-hosted Platform, then the first steps for each",
              paths: [
                "index",
                "getting-started/introduction",
                "getting-started/run-locally",
                "getting-started/everruns-serve",
                "getting-started/docker-compose",
                "getting-started/kubernetes",
                "getting-started/concepts",
                "getting-started/use-in-ai-tools",
              ],
            },
            {
              label: "Framework",
              description:
                "build and run agents inside a Rust application with the everruns crate",
              paths: ["index", "framework/**"],
            },
            {
              label: "agentd",
              description:
                "run agentd standalone or as the Platform data plane: quickstart, production HA, HTTP API, durability guarantees, and restore",
              paths: ["agentd", "agentd/**"],
            },
            {
              label: "Platform",
              description:
                "the feature surface of a running Everruns Platform, self-hosted on your infrastructure; architecture is under Explanation",
              paths: ["features/**", "advanced/**"],
            },
            {
              label: "Built-ins",
              description: "the harness and capability catalog, with tools and parameters",
              paths: ["built-ins/**", "capabilities/**"],
            },
            {
              label: "Guides",
              description: "tutorials and task-oriented how-to guides",
              paths: ["tutorials/**", "how-to/**"],
            },
            {
              label: "Integrations",
              description:
                "model providers, sandboxes, browsers, messaging, and observability vendors",
              paths: [
                "integrations/**",
                "providers/**",
                "observability/**",
              ],
            },
            {
              label: "Explanation",
              description: "architecture and design rationale",
              paths: ["explanation/**"],
            },
            {
              label: "Reference",
              description:
                "interactive generative UI components, the event protocol and CLI commands; REST endpoints live in the OpenAPI schema",
              paths: ["event-reference", "reference/cli/**", "reference/generative-ui/**"],
            },
            {
              label: "Design system",
              description:
                "Slate, the Everruns UI design system: tokens, components, page layouts, icons, and UI writing rules",
              paths: ["design-system/**"],
            },
            {
              label: "Operations",
              description: "environment variables, admin container, and SRE runbooks",
              paths: ["sre/**"],
            },
            {
              label: "Changelog",
              description:
                "what changed in each product, one dated entry per change, newest first; check the release a change shipped in before relying on it",
              paths: ["changelog/**"],
            },
          ],
          // Secondary material a reader can skip, and the machine-readable
          // surfaces that are deliberately absent from the text sets.
          optionalLinks: [
            {
              label: "OpenAPI schema",
              url: `${SITE}${BASE}/api/openapi.json`,
              description:
                "the REST API as OpenAPI 3.0 — authoritative request and response shapes",
            },
            {
              label: "REST API reference",
              url: `${SITE}${BASE}/api/`,
              description: "the same endpoints as browsable pages",
            },
            {
              label: "Source repository",
              url: "https://github.com/everruns/everruns",
              description: "Rust workspace, examples, and contributor conventions",
            },
            {
              label: "everruns crate",
              url: "https://crates.io/crates/everruns",
              description: "the application-facing crate on crates.io",
            },
          ],
          // Starlight renders a sibling anchor link after every heading, whose
          // screen-reader text converts to `[Section titled "..."](#...)` — was
          // 1,325 lines and 8% of llms-full.txt before this filter. Removing
          // the <a> leaves the heading itself untouched. Controls that only
          // work in a browser (the docs home's search field and copy
          // buttons) carry data-llms-ignore.
          customSelectors: { all: ["a.sl-anchor-link", "[data-llms-ignore]"] },
          // Pages are otherwise separated by a blank line, which is
          // indistinguishable from a paragraph break; `# ` headings are no help
          // because shell comments inside code fences start the same way.
          pageSeparator: "\n\n---\n\n",
          // Keep every generated text output focused on prose docs:
          // - The auto-generated OpenAPI reference is large and already
          //   available as a machine-readable schema at /api/openapi.json,
          //   copied there from docs/api/openapi.json by scripts/copy-openapi.mjs.
          // - The notebook-backed tutorial renders as a blob of Jupyter HTML
          //   via <NotebookDoc> (whose route lookup also can't resolve under
          //   the /llms-*.txt routes); the .ipynb source is linked in its
          //   `github` frontmatter for anyone who wants the runnable version.
          // The 404 page is site chrome, not documentation.
          exclude: ["api/**", "tutorials/run-an-agent", "404"],
          // The abridged set drops vendor- and operator-specific long tails
          // that a reader asking how to build or run an agent does not need.
          // They stay in llms-full.txt and in the sets above, so nothing is
          // unreachable. Without this, "abridged" would mean nothing but
          // collapsed whitespace: 91% the size of the complete text.
          excludeSmall: [
            "sre/**",
            "providers/**",
            "observability/**",
            "integrations/**",
            "event-reference",
            "reference/cli/**",
            "capabilities/platform-management",
            "changelog/**",
            "design-system/**",
          ],
        }),
        // Validate internal links and hash anchors at build time so broken
        // links fail CI instead of shipping. Runs last to see final routes.
        starlightLinksValidator({
          // The OpenAPI reference pages are generated by starlight-openapi at
          // build time and validated by that plugin, not authored here.
          exclude: [`${BASE}/api/**`],
          // The Docker Compose guide documents the local stack's URLs
          // (http://localhost:9300/...) as example endpoints, not as site
          // links to follow. Don't treat those as broken links.
          errorOnLocalLinks: false,
        }),
      ],
      editLink: {
        baseUrl: "https://github.com/everruns/everruns/edit/main/apps/docs/",
      },
      lastUpdated: true,
    }),
    perPageMarkdown(),
    sitemapEnhance(),
    changelogMedia({ docsDir: path.resolve(__dirname, "../../docs") }),
  ],
});
