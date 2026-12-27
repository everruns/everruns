// Capability tier fields, merged into `Capability` so the size-capped
// legacy type file does not grow (scripts/lib/check-file-size.sh).
export {};

declare module "./legacy-api-types" {
  interface Capability {
    /**
     * `system` for loop behaviour every harness supplies (compaction, tool
     * search, repair): hidden from pickers, edited in Advanced · Runtime.
     */
    tier?: "agent" | "system";
    /** System capability the loop cannot run without: never switched off. */
    locked?: boolean;
    /** System capability the model profile turns on or off. */
    follows_model?: boolean;
  }
}
