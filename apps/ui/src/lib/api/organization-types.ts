import type { components } from "./generated/openapi";

export type ModelRequestDefaults = components["schemas"]["ModelRequestDefaults"];

/** Full organization details (from API) */
export interface Organization {
  default_model_request_defaults?: ModelRequestDefaults;
  small_model_request_defaults?: ModelRequestDefaults;
  coding_model_request_defaults?: ModelRequestDefaults;
  research_model_request_defaults?: ModelRequestDefaults;
  small_model_id?: string | null;
  /** Research model; null means Automatic. */
  research_model_id?: string | null;
  /** What the research model resolves to now (selection, Automatic pick, or default model). */
  effective_research_model_id?: string | null;
  /** Independent model for the built-in Everruns Chat; null inherits the org default. */
  chat_model_id?: string | null;
  /** Default for coding-harness agents; null falls back to the default model. */
  coding_model_id?: string | null;
  id: string;
  name: string;
  default_model_id: string | null;
  default_harness_id: string | null;
  base_harness_id: string | null;
  /** Default provider per service kind (EVE-569); empty object when none. */
  default_provider_per_service: Record<string, string>;
  /** Who answers guardrail jev checks and the Slack relevance check. */
  system_decisions: SystemDecisionsSource;
  /** Sessions the organization may create per UTC calendar month. */
  monthly_session_limit?: number;
  /** Agents the organization may create per UTC calendar month. */
  monthly_agent_limit?: number;
  created_at: string;
  updated_at: string;
  /**
   * When the org's creator finished or skipped the setup wizard. `null` means
   * onboarding is incomplete; the resume redirect sends the user to /setup.
   */
  onboarding_completed_at: string | null;
}

/** Request to update an organization */
export interface UpdateOrganizationRequest {
  default_model_request_defaults?: ModelRequestDefaults | null;
  small_model_request_defaults?: ModelRequestDefaults | null;
  coding_model_request_defaults?: ModelRequestDefaults | null;
  research_model_request_defaults?: ModelRequestDefaults | null;
  small_model_id?: string | null;
  /** Research model; null returns to Automatic. */
  research_model_id?: string | null;
  /** Independent model for the built-in Everruns Chat; null inherits the org default. */
  chat_model_id?: string | null;
  /** Default for coding-harness agents; null falls back to the default model. */
  coding_model_id?: string | null;
  name?: string;
  default_model_id?: string | null;
  default_harness_id?: string | null;
  base_harness_id?: string | null;
  /** Default provider per service kind (EVE-569); replaces the whole map. */
  default_provider_per_service?: Record<string, string>;
  system_decisions?: SystemDecisionsSource;
  /** Admin only. Accepts 1 to 100,000. */
  monthly_session_limit?: number;
  /** Admin only. Accepts 1 to 100,000. */
  monthly_agent_limit?: number;
}

export type SystemDecisionsSource = "deployment" | "organization";
