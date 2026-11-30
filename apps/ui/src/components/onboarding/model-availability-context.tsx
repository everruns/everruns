"use client";

import { createContext, useContext, type ReactNode } from "react";

/** Hosts can explain account availability without putting billing policy in core. */
export interface ProviderModelAvailability {
  status: "checking" | "available" | "unavailable" | "error";
  message?: ReactNode;
}

export type OnboardingModelAvailability = Readonly<Record<string, ProviderModelAvailability>>;

const ModelAvailabilityContext = createContext<OnboardingModelAvailability>({});

export function OnboardingModelAvailabilityProvider({
  value,
  children,
}: {
  value: OnboardingModelAvailability;
  children: ReactNode;
}) {
  return (
    <ModelAvailabilityContext.Provider value={value}>{children}</ModelAvailabilityContext.Provider>
  );
}

export function useOnboardingModelAvailability() {
  return useContext(ModelAvailabilityContext);
}

export function providerModelsAvailable(
  availability: OnboardingModelAvailability,
  providerId: string,
) {
  const state = availability[providerId];
  return !state || state.status === "available";
}
