import {
  AccountIcon,
  ChatIcon,
  FeaturesIcon,
  HealthIcon,
  OrganizationIcon,
  ProviderIcon,
  TeamIcon,
  TokenIcon,
  VirtualUserIcon,
} from "@/components/icons/facet-icons";
import { AppWindow, ChartGantt, Gauge, Receipt, ShieldCheck, ShieldUser } from "lucide-react";
import { SlackIcon } from "@/components/icons/slack-icon";
import type { NavigationSection } from "@/lib/navigation";
import { registryDomainIcons } from "@/lib/registry-navigation";

// Settings and command search share names, destinations, and feature gates.
export const settingsNavigationSections: NavigationSection[] = [
  {
    label: "Organization",
    items: [
      {
        name: "Organization",
        href: "/settings/organization",
        keywords: [
          "org",
          "organization",
          "organizations",
          "organisation",
          "organisations",
          "quality monitoring",
          "compaction monitoring",
          "team",
          "switch",
        ],
        icon: OrganizationIcon,
        description: "Manage organization defaults and memberships",
      },
      {
        name: "Chat",
        href: "/settings/chat",
        keywords: ["chat", "model", "default", "assistant"],
        icon: ChatIcon,
        description: "Choose the organization model for Everruns Chat",
      },
      {
        name: "Team members",
        href: "/settings/members",
        keywords: ["team", "invite"],
        icon: TeamIcon,
        description: "View and manage team members",
      },
      {
        // Admin registry of MCP presets. Shown only to people who can manage it;
        // everyone else adds their own servers in Settings > MCP servers.
        name: "MCP catalog",
        href: "/settings/mcp-catalog",
        keywords: ["mcp", "mcp servers", "presets", "tool", "integration"],
        icon: registryDomainIcons.mcpServers,
        policy: "mcp_server.manage",
        description: "Manage the MCP presets agents and people can add",
      },
      {
        // Approved plugins; replaced the main-navigation Plugins page.
        name: "Plugins",
        href: "/settings/plugins",
        keywords: ["plugins", "marketplace", "directory", "skills", "approve", "sources"],
        icon: registryDomainIcons.plugins,
        policy: "plugin.view",
        description: "Approve the plugins agents and people may use",
      },
      {
        name: "Slack workspaces",
        href: "/settings/slack",
        icon: SlackIcon,
        description: "Connect Slack workspaces your agents can join",
      },
      {
        name: "Tracing",
        href: "/settings/tracing",
        // A trace waterfall, so it does not repeat the pulse line Health uses.
        icon: ChartGantt,
        keywords: ["braintrust", "langfuse", "langsmith", "otel", "otlp", "traces"],
        description: "Manage agent trace exports",
      },
      {
        name: "Health",
        href: "/settings/health",
        icon: HealthIcon,
        description: "Review pending integration issues and recovery actions",
      },
      {
        name: "Costs",
        href: "/settings/costs",
        keywords: ["budget", "usage policy", "limit", "price list", "rates", "spend", "cost"],
        icon: Receipt,
        description: "See what agents cost, set your own rates, and limit usage",
      },
      {
        name: "Limits",
        href: "/settings/limits",
        keywords: ["schedule", "unattended", "spend", "cap", "runaway"],
        icon: Gauge,
        description: "Limit what schedules and other unattended work may run and spend",
      },
      {
        // External AI clients members use here and which ones the org accepts.
        name: "AI clients",
        href: "/settings/organization-ai-clients",
        keywords: ["claude", "chatgpt", "cursor", "connected clients", "mcp clients", "policy"],
        icon: AppWindow,
        minimumRole: "admin",
        description: "See the AI apps members use here and choose which ones may act",
      },
      {
        name: "Approvals",
        href: "/settings/approvals",
        keywords: [
          "tool approval",
          "auto approval",
          "auto mode",
          "reviewer",
          "rules",
          "protective",
        ],
        icon: ShieldCheck,
        description: "Choose which approval modes agents may use and set rules for every agent",
      },
      {
        name: "Features",
        href: "/settings/features",
        keywords: ["flags", "experimental", "opt-in", "beta"],
        icon: FeaturesIcon,
        description: "Enable optional and experimental capabilities",
      },
    ],
  },
  {
    label: "Personal",
    items: [
      {
        name: "Account",
        href: "/settings/profile",
        keywords: ["account", "profile"],
        icon: AccountIcon,
        description: "Manage your Everruns account",
      },
      {
        name: "Profile",
        href: "/settings/user-profile",
        keywords: ["locale", "timezone", "language", "actor", "name"],
        icon: VirtualUserIcon,
        description: "Your name, locale, and timezone in this organization",
      },
      {
        name: "Connections",
        href: "/settings/connections",
        keywords: ["credentials", "secrets", "github", "gitlab", "daytona", "sign-in"],
        icon: ProviderIcon,
        description: "Provider sign-ins and credentials agents use as you",
      },
      {
        name: "MCP servers",
        href: "/settings/mcp-servers",
        keywords: ["mcp", "mcp servers", "tools"],
        icon: registryDomainIcons.mcpServers,
        description: "MCP servers you add and sign in to for yourself",
      },
      {
        name: "Plugins",
        href: "/settings/my-plugins",
        keywords: ["plugins", "my plugins"],
        icon: registryDomainIcons.plugins,
        description: "Approved plugins you add to your own conversations",
      },
      {
        name: "My AI clients",
        href: "/settings/ai-clients",
        keywords: ["coding agent", "codex", "claude", "cursor", "chatgpt", "connected clients"],
        icon: AppWindow,
        description: "AI apps you approved to use Everruns as you",
      },
      {
        name: "My approvals",
        href: "/settings/my-approvals",
        keywords: ["tool approval", "auto approval", "auto mode", "default mode"],
        icon: ShieldUser,
        description: "The approval mode your sessions start in and your own extra rules",
      },
      {
        name: "Personal access tokens",
        href: "/settings/personal-access-tokens",
        keywords: ["token", "key", "api key", "pat"],
        icon: TokenIcon,
        description: "Manage personal access tokens for programmatic access",
      },
    ],
  },
];
