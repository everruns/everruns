"use client";

// Org setup page — onboarding steps 2 (Configure) and 3 (Done), rendered inside
// the shared OnboardingShell.
//
// Configure: provisioning checklist, independent provider connections and model
// defaults. Connecting expands the catalog without replacing existing defaults.
// Shared connection forms verify credentials and discover models before continuing.
// Done: shown after the model defaults are saved OR setup is skipped (replaces the old
//   redirect straight to /chats). The Done subline is conditional — it only
//   claims a provider is connected when one actually exists; a skip shows a
//   gentle nudge instead. The user proceeds from Done into a real first action,
//   with a provider, that action is the Platform Chat thread. A skipped provider
//   stays actionable through Models → Providers. Both states offer external
//   coding-agent connection for setup and management. The thread is ensured here because the
//   onboarding surfaces render without the sidebar that ensures it everywhere
//   else.

import { useUiTranslations } from "@/providers/locale-provider";
import { usePageReadContext } from "@/components/chat-mode/use-page-read-context";
import { useState, useEffect, useCallback, useRef } from "react";
import { useParams, useRouter } from "next/navigation";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import {
  Building2,
  Check,
  CircleDot,
  Loader2,
  ArrowRight,
  Plus,
  LayoutGrid,
  MessageCircle,
  Users,
  BookOpen,
  SquareTerminal,
} from "lucide-react";
import Link from "next/link";
import { Button } from "@/components/ui/button";
import { Card } from "@/components/ui/card";
import { Skeleton } from "@/components/ui/skeleton";
import { getOrganization, completeOrgOnboarding } from "@/lib/api/organizations";
import { listHarnesses } from "@/lib/api/harnesses";
import { useProviders } from "@/hooks/use-providers";
import { usePageTitle } from "@/hooks";
import { ModelsSetup } from "@/components/onboarding/models-setup";
import {
  providerModelsAvailable,
  useOnboardingModelAvailability,
} from "@/components/onboarding/model-availability-context";
import { queryKeys } from "@/lib/query-keys";
import { useOrg } from "@/providers/org-provider";
import { usePlatformChatThread } from "@/hooks/use-platform-chat-thread";
import { OnboardingShell } from "@/components/onboarding/onboarding-shell";
import { CodingAgentConnectAction } from "@/components/layout/mcp-connect-button";
import { useOnboardingArc } from "@/components/onboarding/onboarding-arc-context";
import type { ApiError } from "@/lib/api/client";

interface SetupStep {
  label: string;
  description: string;
  check: (ctx: StepContext) => boolean;
}

interface StepContext {
  orgLoaded: boolean;
  harnessCount: number;
  defaultHarnessId: string | null;
  baseHarnessId: string | null;
}

// Provisioning checks only. Connections and model selection stay actionable
// below the checklist until the person continues or skips.
const SETUP_STEPS: SetupStep[] = [
  {
    label: "Organisation created",
    description: "Your new organisation has been provisioned",
    check: (ctx) => ctx.orgLoaded,
  },
  {
    label: "Harnesses provisioned",
    description: "Built-in harnesses are ready",
    check: (ctx) => ctx.harnessCount > 0,
  },
  {
    label: "Settings initialised",
    description: "Default and base harnesses have been assigned",
    check: (ctx) => !!ctx.defaultHarnessId && !!ctx.baseHarnessId,
  },
];

const STEP_DELAY_MS = 400;

// Docs base used elsewhere in the app (see capabilities page).
const DOCS_URL = "https://everruns.com/docs";

export default function OrgSetupPage() {
  const { orgId } = useParams<{ orgId: string }>();
  return <OrgSetupContent key={orgId} orgId={orgId} />;
}

function OrgSetupContent({ orgId }: { orgId: string }) {
  const ui = useUiTranslations();
  usePageTitle(ui("Org Setup"));
  const router = useRouter();
  const queryClient = useQueryClient();
  const { currentOrg, organizations, setCurrentOrg, isSwitching } = useOrg();
  // Arc position: Configure is OSS step 1, Done is OSS step 2. A wrapper arc
  // (e.g. SaaS with a prepended "Verify") shifts indices/labels via context so
  // the stepper stays continuous across the whole journey.
  const arc = useOnboardingArc();
  // Precreated, pinned Platform Chat thread — the landing place after Done.
  const { thread: platformChatThread } = usePlatformChatThread({ ensure: true });

  const {
    data: org,
    isLoading: orgLoading,
    isError: orgError,
    error: orgErrorDetail,
  } = useQuery({
    queryKey: queryKeys.organizations.detail(orgId),
    queryFn: () => getOrganization(orgId),
    staleTime: 30_000,
    refetchInterval: (query) => {
      const data = query.state.data;
      return data?.default_harness_id && data?.base_harness_id ? false : 5_000;
    },
  });

  // Gate harness query on org cookie being set for the correct org
  const orgReady = currentOrg?.public_id === orgId && !isSwitching;

  const { data: harnesses = [] } = useQuery({
    queryKey: [...queryKeys.harnesses.all, orgId],
    queryFn: () => listHarnesses(),
    enabled: orgReady,
    staleTime: 30_000,
    refetchInterval: (query) => {
      const data = query.state.data ?? [];
      return data.length > 0 ? false : 5_000;
    },
  });

  // Connections remain additive, including when the host provisioned a provider.
  const { data: providers = [] } = useProviders();
  const availability = useOnboardingModelAvailability();
  const hasProvider = providers.some(
    (provider) =>
      provider.status === "active" &&
      (provider.api_key_set || provider.managed) &&
      providerModelsAvailable(availability, provider.id),
  );

  // Set current org once loaded — derive role from membership list when available
  useEffect(() => {
    if (org) {
      const membership = organizations.find((o) => o.public_id === org.id);
      setCurrentOrg({ public_id: org.id, name: org.name, role: membership?.role ?? "owner" });
    }
  }, [org, organizations, setCurrentOrg]);

  const stepContext: StepContext = {
    orgLoaded: !!org,
    harnessCount: harnesses.length,
    defaultHarnessId: org?.default_harness_id ?? null,
    baseHarnessId: org?.base_harness_id ?? null,
  };

  const allReady = SETUP_STEPS.every((s) => s.check(stepContext));

  // Animated step completion — reveal one at a time, with cleanup on unmount
  const [completedCount, setCompletedCount] = useState(0);
  const timersRef = useRef<ReturnType<typeof setTimeout>[]>([]);

  useEffect(() => {
    const timers = timersRef.current;
    return () => {
      for (const id of timers) clearTimeout(id);
    };
  }, []);

  const animateSteps = useCallback(() => {
    let idx = 0;
    const tick = () => {
      idx += 1;
      setCompletedCount(idx);
      if (idx < SETUP_STEPS.length) {
        timersRef.current.push(setTimeout(tick, STEP_DELAY_MS));
      }
    };
    timersRef.current.push(setTimeout(tick, STEP_DELAY_MS));
  }, []);

  // Trigger animation once all checks pass
  const [animationStarted, setAnimationStarted] = useState(false);
  useEffect(() => {
    if (allReady && !animationStarted) {
      setAnimationStarted(true);
      animateSteps();
    }
  }, [allReady, animationStarted, animateSteps]);

  const allAnimated = completedCount >= SETUP_STEPS.length;

  // --- Done step state ---
  // `done` flips when the user finishes the provider form or skips. We track
  // whether a provider was actually configured (vs. skipped) so the Done copy
  // never claims a connection that doesn't exist. `hasProvider` covers the
  // already-configured case; `providerJustConfigured` covers a fresh create
  // before the providers query refetches.
  const [done, setDone] = useState(false);
  const [providerJustConfigured, setProviderJustConfigured] = useState(false);
  const providerConnected = hasProvider || providerJustConfigured;

  // Durably mark onboarding complete (finish OR skip), then reveal the Done
  // step. Best-effort: on failure we still proceed to Done — the resume redirect
  // may re-show setup on the next entry, which is acceptable. On success we seed
  // the org-detail cache so the resume redirect immediately sees completion and
  // does not bounce the user back here after they navigate away.
  const finishOnboarding = useCallback(async () => {
    try {
      const updated = await completeOrgOnboarding(orgId);
      queryClient.setQueryData(queryKeys.organizations.detail(orgId), updated);
    } catch {
      // Intentionally ignored — completion is best-effort.
    }
    setDone(true);
  }, [orgId, queryClient]);

  usePageReadContext({
    fields: ["connected_provider_count", "setup_state"],
    values: {
      connected_provider_count: String(
        orgReady
          ? providers.filter((provider) => provider.api_key_set || provider.managed).length
          : 0,
      ),
      setup_state: done ? "complete" : "configure",
    },
    entityType: "organization_setup",
    entityId: orgId,
    label: ui("Organization setup"),
  });

  // --- Loading skeleton ---
  if (orgLoading && !org) {
    return (
      <div className="flex min-h-screen items-center justify-center p-4">
        <Card className="w-full max-w-lg p-8">
          <div className="flex flex-col items-center gap-4">
            <Skeleton className="h-12 w-12" />
            <Skeleton className="h-6 w-48" />
            <Skeleton className="h-4 w-64" />
          </div>
          <div className="mt-8 space-y-4">
            <Skeleton className="h-12 w-full" />
            <Skeleton className="h-12 w-full" />
            <Skeleton className="h-12 w-full" />
            <Skeleton className="h-12 w-full" />
          </div>
        </Card>
      </div>
    );
  }

  // --- Error state ---
  if (orgError) {
    const is404 = (orgErrorDetail as ApiError)?.status === 404;
    return (
      <div className="flex min-h-screen items-center justify-center p-4">
        <Card className="w-full max-w-lg p-8 text-center">
          <div className="flex flex-col items-center gap-4">
            <div className="flex h-12 w-12 items-center justify-center bg-primary/10">
              <Building2 className="h-6 w-6 text-primary" />
            </div>
            <h1 className="text-xl font-semibold">
              {is404 ? ui("Organization not found") : ui("Failed to load organization")}
            </h1>
            {!is404 && (
              <p role="alert" className="text-sm text-muted-foreground">
                {ui("Something went wrong loading this organisation. Please retry.")}
              </p>
            )}
            <Button variant="outline" onClick={() => router.push("/chats")}>
              {ui("Go to dashboard")}
            </Button>
          </div>
        </Card>
      </div>
    );
  }

  // --- Done step (Frame 6) ---
  if (done) {
    return (
      <div className="flex min-h-screen items-center justify-center bg-background bg-brand-dots p-4">
        <OnboardingShell
          steps={arc.steps}
          currentIndex={arc.stepIndex(2)}
          stepLabel={arc.stepLabel(2)}
          brand={{
            eyebrow: "Setup complete",
            headline:
              "Deploy your first agent and keep it running through restarts, deploys, and outages.",
            features: [
              { label: ui("Durable execution engine"), done: true },
              { label: ui("Agent harnesses & capabilities"), done: true },
              { label: ui("Session traces & evals"), done: true },
            ],
          }}
        >
          <div className="max-w-[460px]">
            <div className="mb-6 flex h-12 w-12 items-center justify-center border border-accent/40 bg-accent/[0.12] text-accent-foreground">
              <Check className="icon-sharp h-6 w-6" strokeWidth={2.2} />
            </div>
            <h1 className="text-[28px] font-semibold tracking-[-0.02em]">
              {ui("You’re all set.")}
            </h1>
            <p className="mt-3 text-[15px] leading-relaxed text-muted-foreground">
              {providerConnected ? (
                <>
                  {org?.name ?? ui("Your workspace")}{" "}
                  {ui(
                    "is provisioned and connected to a model provider. Deploy your first agent and keep it running — through restarts, deploys, and outages.",
                  )}
                </>
              ) : (
                <>
                  {org?.name ?? ui("Your workspace")}{" "}
                  {ui(
                    "is ready. Add a model provider to run agents, including Platform Chat. You can connect your coding agent for setup and management now.",
                  )}
                </>
              )}
            </p>

            {/* A skipped provider must remain actionable before the first run. */}
            <Link
              href={
                providerConnected
                  ? platformChatThread
                    ? `/chats/${platformChatThread.id}`
                    : "/chats"
                  : "/models/providers"
              }
              className="mt-6 flex items-center gap-3.5 bg-primary px-5 py-4 text-primary-foreground transition-colors hover:bg-primary/90"
            >
              <span className="flex h-9 w-9 flex-shrink-0 items-center justify-center border border-accent/50 bg-accent/[0.15] text-accent">
                {providerConnected ? (
                  <MessageCircle className="icon-sharp h-[18px] w-[18px]" strokeWidth={2} />
                ) : (
                  <Plus className="icon-sharp h-[18px] w-[18px]" strokeWidth={2} />
                )}
              </span>
              <span className="flex-1">
                <span className="block text-[15px] font-semibold">
                  {providerConnected ? ui("Open Platform Chat") : ui("Add a model provider")}
                </span>
                <span className="block text-xs text-primary-foreground/60">
                  {providerConnected
                    ? ui("Ask it to create your first agent, or just start talking")
                    : ui("Connect a provider to start running agents")}
                </span>
              </span>
              <ArrowRight className="icon-sharp h-[18px] w-[18px] text-accent" strokeWidth={2} />
            </Link>

            <CodingAgentConnectAction className="mt-3 flex w-full items-center gap-3.5 border px-5 py-4 text-left text-foreground transition-colors hover:bg-muted focus-visible:outline-ring">
              <SquareTerminal className="size-5 shrink-0 text-muted-foreground" />
              <span className="flex-1">
                <span className="block text-sm font-semibold">
                  {ui("Connect your coding agent")}
                </span>
                <span className="block text-xs text-muted-foreground">
                  {ui("Use Everruns from Claude Code, Codex, Cursor, or Gemini CLI")}
                </span>
              </span>
              <ArrowRight className="size-4 shrink-0" />
            </CodingAgentConnectAction>

            <div className="mt-3.5 flex gap-2.5">
              <Link
                href="/agents/new"
                className="flex flex-1 flex-col gap-2 border p-3.5 text-foreground transition-colors hover:bg-muted"
              >
                <Plus
                  className="icon-sharp h-[18px] w-[18px] text-muted-foreground"
                  strokeWidth={1.8}
                />
                <span className="text-[13px] font-medium">{ui("Create an agent")}</span>
              </Link>
              <Link
                href="/agents/examples"
                className="flex flex-1 flex-col gap-2 border p-3.5 text-foreground transition-colors hover:bg-muted"
              >
                <LayoutGrid
                  className="icon-sharp h-[18px] w-[18px] text-muted-foreground"
                  strokeWidth={1.8}
                />
                <span className="text-[13px] font-medium">{ui("Browse templates")}</span>
              </Link>
              <Link
                href="/settings/members"
                className="flex flex-1 flex-col gap-2 border p-3.5 text-foreground transition-colors hover:bg-muted"
              >
                <Users
                  className="icon-sharp h-[18px] w-[18px] text-muted-foreground"
                  strokeWidth={1.8}
                />
                <span className="text-[13px] font-medium">{ui("Invite your team")}</span>
              </Link>
              <a
                href={DOCS_URL}
                target="_blank"
                rel="noreferrer"
                className="flex flex-1 flex-col gap-2 border p-3.5 text-foreground transition-colors hover:bg-muted"
              >
                <BookOpen
                  className="icon-sharp h-[18px] w-[18px] text-muted-foreground"
                  strokeWidth={1.8}
                />
                <span className="text-[13px] font-medium">{ui("Read the docs")}</span>
              </a>
            </div>
          </div>
        </OnboardingShell>
      </div>
    );
  }

  // --- Configure step (Frame 5): provisioning checklist + provider form ---
  return (
    <div className="flex min-h-screen items-center justify-center bg-background bg-brand-dots p-4">
      <OnboardingShell
        steps={arc.steps}
        currentIndex={arc.stepIndex(1)}
        stepLabel={arc.stepLabel(1)}
        brand={{
          eyebrow: ui("Step {current} / {total}", {
            current: arc.stepIndex(1) + 1,
            total: arc.steps.length,
          }),
          headline: "Bring your own model. Keys encrypted at rest.",
          features: [
            { label: ui("Durable execution engine"), done: true },
            { label: ui("Agent harnesses & capabilities"), done: true },
            { label: ui("Session traces & evals") },
          ],
        }}
      >
        <div className="w-full max-w-[460px]">
          <h1 className="text-[22px] font-semibold tracking-[-0.02em]">
            {ui("Setting up")} {org?.name}
          </h1>
          <p className="mt-1 text-sm text-muted-foreground">
            {allReady
              ? ui("Your workspace is ready. Connect providers and choose your default model.")
              : ui("We’re provisioning your durable workspace. One last thing to finish.")}
          </p>

          <details className="mt-4 border-b pb-4" open={!(allReady && allAnimated)}>
            <summary className="cursor-pointer text-xs text-muted-foreground">
              {allReady && allAnimated ? ui("Workspace ready") : ui("Preparing your workspace…")}
            </summary>
            <div className="mt-3 space-y-3">
              {SETUP_STEPS.map((step, i) => {
                const passed = step.check(stepContext);
                const animated = i < completedCount;

                // Completed and animated — sharp navy check badge (0px radius,
                // matches the stepper)
                if (passed && animated) {
                  return (
                    <div key={step.label} className="flex items-center gap-3">
                      <div className="flex h-[26px] w-[26px] shrink-0 items-center justify-center border border-primary bg-primary text-primary-foreground">
                        <Check className="icon-sharp h-[13px] w-[13px]" strokeWidth={2.5} />
                      </div>
                      <div>
                        <p className="text-sm font-medium">{ui(step.label)}</p>
                        <p className="text-xs text-muted-foreground">{ui(step.description)}</p>
                      </div>
                    </div>
                  );
                }

                // In progress (first non-animated step when checks are passing)
                if (passed && !animated) {
                  return (
                    <div key={step.label} className="flex items-center gap-3">
                      <div className="flex h-[26px] w-[26px] shrink-0 items-center justify-center">
                        <Loader2 className="h-4 w-4 animate-spin text-primary" />
                      </div>
                      <div>
                        <p className="text-sm font-medium">{ui(step.label)}</p>
                        <p className="text-xs text-muted-foreground">{ui(step.description)}</p>
                      </div>
                    </div>
                  );
                }

                // Pending
                return (
                  <div key={step.label} className="flex items-center gap-3 opacity-40">
                    <div className="flex h-[26px] w-[26px] shrink-0 items-center justify-center">
                      <CircleDot className="icon-sharp h-4 w-4 text-muted-foreground/50" />
                    </div>
                    <div>
                      <p className="text-sm font-medium">{ui(step.label)}</p>
                      <p className="text-xs text-muted-foreground">{ui(step.description)}</p>
                    </div>
                  </div>
                );
              })}
            </div>
          </details>

          {/* Provider inventory and model defaults — after provisioning completes. */}
          <div
            className={`mt-6 transition-opacity duration-500 ${allAnimated && allReady ? "opacity-100" : "opacity-0 pointer-events-none"}`}
          >
            {org && orgReady && allReady && allAnimated && (
              <ModelsSetup
                organization={org}
                onContinue={async () => {
                  setProviderJustConfigured(true);
                  await finishOnboarding();
                }}
                onSkip={finishOnboarding}
              />
            )}
          </div>
        </div>
      </OnboardingShell>
    </div>
  );
}
