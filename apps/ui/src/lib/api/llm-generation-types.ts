// The data of an `llm.generation` event, as the Events view reads it.
// Events store the prompt apart (knowledge/execution/llm-request-store.md):
// `request` names its parts and `messages` is empty until it is fetched.

import type { LlmGenerationMetadata, Message } from "./legacy-api-types";
import type { LlmGenerationOutput, ToolDefinitionSummary } from "./schema-types";
import type { LlmRequestRef } from "./schema-types";

/** Data for llm.generation event */
export interface LlmGenerationData {
  /** Empty when the prompt is stored apart: `request` names its parts. */
  messages: Message[];
  tools?: ToolDefinitionSummary[];
  /** Provider request body, when captured and stored inline. */
  request_body?: unknown;
  /** The prompt's stored parts; fetch them with `getSessionGenerationRequest`. */
  request?: LlmRequestRef;
  output: LlmGenerationOutput;
  metadata: LlmGenerationMetadata;
}
