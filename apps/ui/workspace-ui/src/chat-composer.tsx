"use client";

// Extracted from the console ChatComposer. Hosts own model controls, upload transport and
// send recovery; this component owns entry, autocomplete, focus and the Send/Stop lifecycle.
import {
  useId,
  useRef,
  useState,
  type ReactNode,
  type RefObject,
  type HTMLAttributes,
  type ClipboardEventHandler,
} from "react";
import {
  AtSign,
  ImagePlus,
  Loader2,
  Mic,
  MicOff,
  Send,
  StopCircle,
  X,
  Terminal,
  Sparkles,
} from "lucide-react";
import { ComposerSurface, ComposerInput, ComposerToolbar } from "./surfaces";
import { ComposerAutocomplete } from "./composer-autocomplete";
import { cn } from "./utils";

export interface ComposerCommand {
  name: string;
  description: string;
  source?: string;
}
export interface ParticipantMentionOption {
  id: string;
  label: string;
  description?: string;
}
export interface MentionQuery {
  start: number;
  end: number;
  query: string;
}
export function getMentionQuery(value: string, cursor: number): MentionQuery | null {
  const beforeCursor = value.slice(0, cursor);
  const match = /(?:^|\s)@([^\s@]*)$/.exec(beforeCursor);
  return match ? { start: beforeCursor.lastIndexOf("@"), end: cursor, query: match[1] } : null;
}
export function shouldShowCommandAutocomplete(input: string): boolean {
  return /^\/\S*$/.test(input);
}

/** All product copy is provided by the host's locale catalog. No implicit global provider. */
export interface ComposerLabels {
  message: string;
  send: string;
  stop: string;
  attach: string;
  uploading: string;
  commands: string;
  noCommands: string;
  participants: string;
  noParticipants: string;
  noMatchingParticipants: string;
  removeMention: (name: string) => string;
  startVoice: string;
  endVoice: string;
}
export interface ChatComposerProps<C extends ComposerCommand = ComposerCommand> {
  value: string;
  onValueChange: (value: string) => void;
  onSubmit: () => void | Promise<void>;
  canSubmit: boolean;
  labels: ComposerLabels;
  placeholder?: string;
  /** Entry readiness; independent of the model/settings slot so users can recover. */
  disabled?: boolean;
  busy?: boolean;
  uploading?: boolean;
  active?: boolean;
  onStop?: () => void;
  stopping?: boolean;
  inputRef?: RefObject<HTMLTextAreaElement | null>;
  commands?: readonly C[];
  onCommandSelect?: (command: C) => void | Promise<void>;
  mentionOptions?: readonly ParticipantMentionOption[];
  selectedMention?: ParticipantMentionOption | null;
  onMentionChange?: (mention: ParticipantMentionOption | null) => void;
  attachments?: ReactNode;
  hasAttachments?: boolean;
  onAddFiles?: (files: File[]) => void;
  accept?: string;
  onPaste?: ClipboardEventHandler<HTMLTextAreaElement>;
  dragging?: boolean;
  dropZoneProps?: HTMLAttributes<HTMLDivElement>;
  /** Host-specific model, reasoning and verbosity controls. */
  controls?: ReactNode;
  notice?: ReactNode;
  voice?: { active: boolean; pending: boolean; onToggle: () => void };
  className?: string;
}
export function ChatComposer<C extends ComposerCommand>({
  value,
  onValueChange,
  onSubmit,
  canSubmit,
  labels,
  placeholder,
  disabled = false,
  busy = false,
  uploading = false,
  active = false,
  onStop,
  stopping = false,
  inputRef: suppliedInputRef,
  commands = [],
  onCommandSelect,
  mentionOptions = [],
  selectedMention,
  onMentionChange,
  attachments,
  hasAttachments = false,
  onAddFiles,
  accept,
  onPaste,
  dragging,
  dropZoneProps,
  controls,
  notice,
  voice,
  className,
}: ChatComposerProps<C>) {
  const ownInputRef = useRef<HTMLTextAreaElement>(null);
  const inputRef = suppliedInputRef ?? ownInputRef;
  const fileInputRef = useRef<HTMLInputElement>(null);
  const listId = useId();
  const [dismissedCommandValue, setDismissedCommandValue] = useState<string | null>(null);
  const [mentionQuery, setMentionQuery] = useState<MentionQuery | null>(null);
  const showCommands =
    !disabled &&
    !!onCommandSelect &&
    commands.length > 0 &&
    shouldShowCommandAutocomplete(value) &&
    dismissedCommandValue !== value &&
    !mentionQuery;
  const showMentions = !disabled && !!onMentionChange && mentionQuery !== null;
  const query = value.slice(1).toLowerCase();
  const commandItems = commands
    .filter((c) => `${c.name} ${c.description}`.toLowerCase().includes(query))
    .map((command) => ({ id: command.name, command }));
  const mentioned = mentionOptions.filter((option) =>
    `${option.label} ${option.description ?? ""}`
      .toLocaleLowerCase()
      .includes((mentionQuery?.query ?? "").toLocaleLowerCase()),
  );
  const showStop = active && !!onStop && !value.trim() && !hasAttachments;
  const submit = async () => {
    if (!canSubmit || disabled) return;
    await onSubmit();
    setDismissedCommandValue(value);
    setMentionQuery(null);
    inputRef.current?.focus();
  };
  const selectMention = (option: ParticipantMentionOption) => {
    if (!mentionQuery || !onMentionChange) return;
    onValueChange(`${value.slice(0, mentionQuery.start)}${value.slice(mentionQuery.end)}`);
    onMentionChange(option);
    setMentionQuery(null);
    window.requestAnimationFrame(() => {
      inputRef.current?.focus();
      inputRef.current?.setSelectionRange(mentionQuery.start, mentionQuery.start);
    });
  };
  return (
    <div className={cn("er-chat-composer", className)}>
      <form
        onSubmit={(event) => {
          event.preventDefault();
          void submit();
        }}
      >
        {notice}
        {onAddFiles && (
          <input
            ref={fileInputRef}
            type="file"
            accept={accept}
            multiple
            hidden
            disabled={disabled || uploading}
            aria-label={labels.attach}
            onChange={(event) => {
              if (event.target.files?.length) onAddFiles(Array.from(event.target.files));
              event.target.value = "";
            }}
          />
        )}
        {attachments}
        <ComposerSurface
          className={cn(dragging && "er-dragging", disabled && "er-disabled")}
          {...(disabled ? {} : dropZoneProps)}
        >
          <ComposerAutocomplete
            id={listId}
            inputRef={inputRef}
            items={mentioned}
            label={labels.participants}
            emptyMessage={
              mentionOptions.length ? labels.noMatchingParticipants : labels.noParticipants
            }
            visible={showMentions}
            onSelect={selectMention}
            onDismiss={() => setMentionQuery(null)}
            renderItem={(option) => (
              <>
                <AtSign />
                <span>
                  <strong>{option.label}</strong>
                  {option.description && <small>{option.description}</small>}
                </span>
              </>
            )}
          />
          <ComposerAutocomplete
            id={listId}
            inputRef={inputRef}
            items={commandItems}
            label={labels.commands}
            emptyMessage={labels.noCommands}
            visible={showCommands}
            onSelect={async ({ command }) => {
              setDismissedCommandValue(value);
              await onCommandSelect?.(command);
              inputRef.current?.focus();
            }}
            onDismiss={() => setDismissedCommandValue(value)}
            renderItem={({ command }) => (
              <>
                {command.source === "system" ? <Terminal /> : <Sparkles />}
                <code>/{command.name}</code>
                <small>{command.description}</small>
              </>
            )}
          />
          {selectedMention && onMentionChange && (
            <div className="er-composer-mention" data-testid="participant-mention-token">
              <span>
                <AtSign />
                {selectedMention.label}
                <button
                  type="button"
                  aria-label={labels.removeMention(selectedMention.label)}
                  onClick={() => {
                    onMentionChange(null);
                    inputRef.current?.focus();
                  }}
                >
                  <X />
                </button>
              </span>
            </div>
          )}
          <ComposerInput
            ref={inputRef}
            value={value}
            aria-label={labels.message}
            placeholder={placeholder}
            disabled={disabled}
            role={onCommandSelect || onMentionChange ? "combobox" : undefined}
            aria-autocomplete={onCommandSelect || onMentionChange ? "list" : undefined}
            aria-expanded={
              onCommandSelect || onMentionChange ? showCommands || showMentions : undefined
            }
            aria-controls={showCommands || showMentions ? listId : undefined}
            onChange={(event) => {
              onValueChange(event.target.value);
              setDismissedCommandValue(null);
              setMentionQuery(
                onMentionChange
                  ? getMentionQuery(event.target.value, event.target.selectionStart)
                  : null,
              );
            }}
            onPaste={onPaste}
            onKeyDown={(event) => {
              if (event.nativeEvent.isComposing || showCommands || showMentions) return;
              if (
                event.key === "Backspace" &&
                selectedMention &&
                !value.length &&
                onMentionChange
              ) {
                event.preventDefault();
                onMentionChange(null);
                return;
              }
              if (event.key === "Enter" && !event.shiftKey) {
                event.preventDefault();
                void submit();
              }
            }}
          />
          <ComposerToolbar>
            <div className="er-composer-controls">
              {onAddFiles && (
                <button
                  type="button"
                  className="er-composer-button"
                  disabled={disabled || uploading}
                  aria-label={labels.attach}
                  title={labels.attach}
                  onClick={() => fileInputRef.current?.click()}
                >
                  <ImagePlus />
                </button>
              )}
              {controls}
            </div>
            <div className="er-composer-actions">
              {voice && (
                <button
                  type="button"
                  className="er-composer-button"
                  aria-pressed={voice.active}
                  disabled={voice.pending || (disabled && !voice.active)}
                  onClick={voice.onToggle}
                  aria-label={voice.active ? labels.endVoice : labels.startVoice}
                  title={voice.active ? labels.endVoice : labels.startVoice}
                >
                  {voice.pending ? (
                    <Loader2 className="er-spin" />
                  ) : voice.active ? (
                    <MicOff />
                  ) : (
                    <Mic />
                  )}
                </button>
              )}
              {showStop ? (
                <button
                  type="button"
                  className="er-composer-button er-stop"
                  disabled={stopping}
                  onClick={onStop}
                  aria-label={labels.stop}
                  title={labels.stop}
                >
                  {stopping ? <Loader2 className="er-spin" /> : <StopCircle />}
                </button>
              ) : (
                <button
                  type="submit"
                  className="er-composer-button er-send"
                  disabled={!canSubmit || disabled}
                  aria-label={labels.send}
                  title={uploading ? labels.uploading : labels.send}
                >
                  {busy || uploading ? <Loader2 className="er-spin" /> : <Send />}
                </button>
              )}
            </div>
          </ComposerToolbar>
        </ComposerSurface>
      </form>
    </div>
  );
}
