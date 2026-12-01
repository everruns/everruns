"use client";

// Platform adapter: model controls and upload clients stay outside the shared composer.
import { useUiTranslations, useLocale } from "@/providers/locale-provider";
import { ChatComposer as WorkspaceChatComposer } from "@everruns/workspace-ui";
import { ModelEffortMenu } from "./model-effort-menu";
import { ImageAttachments } from "./image-attachments";
import { FileAttachments } from "./file-attachments";
import type { PendingFile } from "@/lib/api/files";
import type { ParticipantMentionOption } from "@everruns/workspace-ui";
import { CHAT_CLIENT_HINTS } from "@/lib/chat-client-hints";
import { ALLOWED_IMAGE_TYPES } from "@/lib/api/types";
import { ALLOWED_FILE_EXTENSIONS } from "@/lib/api/files";
import type {
  CommandDescriptor,
  Controls,
  Model,
  ReasoningEffortConfig,
  VerbosityConfig,
} from "@/lib/api/types";
import type { PendingImage } from "@/lib/api/images";
export function ChatComposer({
  commands,
  models,
  inputValue,
  onInputChange,
  onSubmit,
  onCommandSelect,
  mentionOptions = [],
  selectedMention = null,
  onMentionChange,
  pendingImages,
  hasImages,
  removeImage,
  addFiles,
  pendingFiles,
  hasFiles,
  removeFileAttachment,
  supportsPdf,
  isDraggingOver,
  dropZoneProps,
  handlePaste,
  placeholder,
  selectedModelId,
  recentModels,
  onModelChange,
  modelTriggerLabel,
  defaultModelOptionLabel,
  supportsReasoning,
  reasoningEffort,
  reasoningEffortConfig,
  defaultEffortName,
  getReasoningEffortName,
  onReasoningEffortChange,
  supportsVerbosity,
  verbosity,
  verbosityConfig,
  defaultVerbosityName,
  getVerbosityName,
  onVerbosityChange,
  isActive,
  cancelCurrentTurn,
  canSubmit,
  modelReady,
  modelLoading,
  hideModelNotice = false,
  hideModelPicker = false,
  isUploading,
  sendPending,
  textareaRef,
  voiceEnabled = false,
  voiceActive = false,
  voicePending = false,
  onToggleVoice,
}: {
  commands: CommandDescriptor[];
  models: Model[];
  inputValue: string;
  onInputChange: (value: string) => void;
  onSubmit: (controls?: Controls) => Promise<void>;
  onCommandSelect: (cmd: CommandDescriptor, controls?: Controls) => Promise<void> | void;
  mentionOptions?: ParticipantMentionOption[];
  selectedMention?: ParticipantMentionOption | null;
  onMentionChange?: (participant: ParticipantMentionOption | null) => void;
  pendingImages: PendingImage[];
  hasImages: boolean;
  removeImage: (tempId: string) => void;
  addFiles: (files: File[]) => void;
  pendingFiles: PendingFile[];
  hasFiles: boolean;
  removeFileAttachment: (tempId: string) => void;
  supportsPdf: boolean;
  isDraggingOver: boolean;
  dropZoneProps: React.HTMLAttributes<HTMLDivElement>;
  handlePaste: React.ClipboardEventHandler<HTMLTextAreaElement>;
  /** Overrides the generic prompt, e.g. to name the agent being replied to. */
  placeholder?: string;
  selectedModelId: string;
  recentModels: Model[];
  onModelChange: (value: string) => void;
  modelTriggerLabel: string;
  defaultModelOptionLabel: string;
  supportsReasoning: boolean;
  reasoningEffort: string;
  reasoningEffortConfig?: ReasoningEffortConfig;
  defaultEffortName: string;
  getReasoningEffortName: (value: string) => string;
  onReasoningEffortChange: (value: string) => void;
  supportsVerbosity: boolean;
  verbosity: string;
  verbosityConfig?: VerbosityConfig;
  defaultVerbosityName: string;
  getVerbosityName: (value: string) => string;
  onVerbosityChange: (value: string) => void;
  isActive: boolean;
  cancelCurrentTurn: { mutate: () => void; isPending?: boolean };
  canSubmit: boolean;
  modelReady: boolean;
  modelLoading: boolean;
  /** Hide the model-required notice above the input; the surrounding empty state already guides model choice. */
  hideModelNotice?: boolean;
  hideModelPicker?: boolean;
  isUploading: boolean;
  sendPending: boolean;
  textareaRef: React.RefObject<HTMLTextAreaElement | null>;
  voiceEnabled?: boolean;
  voiceActive?: boolean;
  voicePending?: boolean;
  onToggleVoice?: () => void;
}) {
  const ui = useUiTranslations();
  const { backendLocale, t } = useLocale();
  const buildControls = (): Controls | undefined =>
    selectedModelId || reasoningEffort || verbosity
      ? {
          ...(selectedModelId && { model_id: selectedModelId }),
          locale: backendLocale,
          hints: CHAT_CLIENT_HINTS,
          ...(reasoningEffort && supportsReasoning && { reasoning: { effort: reasoningEffort } }),
          ...(verbosity && supportsVerbosity && { verbosity }),
        }
      : { locale: backendLocale, hints: CHAT_CLIENT_HINTS };

  const inputPlaceholder =
    placeholder ?? (commands.length ? t("type_message_or_commands") : t("type_message"));

  return (
    <WorkspaceChatComposer
      value={inputValue}
      onValueChange={onInputChange}
      onSubmit={() => onSubmit(buildControls())}
      canSubmit={canSubmit}
      commands={commands}
      onCommandSelect={(cmd) => onCommandSelect(cmd, buildControls())}
      mentionOptions={mentionOptions}
      selectedMention={selectedMention}
      onMentionChange={onMentionChange}
      inputRef={textareaRef}
      disabled={!modelReady && !modelLoading}
      busy={sendPending}
      uploading={isUploading}
      active={isActive}
      onStop={() => cancelCurrentTurn.mutate()}
      stopping={cancelCurrentTurn.isPending}
      placeholder={inputPlaceholder}
      attachments={
        <>
          {hasImages && <ImageAttachments images={pendingImages} onRemove={removeImage} />}
          {hasFiles && <FileAttachments files={pendingFiles} onRemove={removeFileAttachment} />}
        </>
      }
      hasAttachments={hasImages || hasFiles}
      onAddFiles={addFiles}
      accept={[...ALLOWED_IMAGE_TYPES, ...(supportsPdf ? ALLOWED_FILE_EXTENSIONS : [".zip"])].join(
        ",",
      )}
      onPaste={handlePaste}
      dragging={isDraggingOver}
      dropZoneProps={dropZoneProps}
      notice={
        !modelReady && !hideModelNotice ? (
          <p role="status" className="text-sm text-muted-foreground">
            {modelLoading ? t("chat_model_loading") : t("chat_model_required")}
          </p>
        ) : undefined
      }
      voice={
        voiceEnabled && onToggleVoice
          ? { active: voiceActive, pending: voicePending, onToggle: onToggleVoice }
          : undefined
      }
      labels={{
        message: inputPlaceholder,
        send: ui("Send"),
        stop: t("cancel_current_turn"),
        attach: t("attach_images"),
        uploading: t("uploading_images"),
        commands: ui("Available commands"),
        noCommands: ui("No matching commands"),
        participants: ui("Address a participant"),
        noParticipants: ui("No participants available"),
        noMatchingParticipants: ui("No matching participants"),
        removeMention: (name) => ui("Remove mention of {value0}", { value0: name }),
        startVoice: ui("Start voice session"),
        endVoice: ui("End voice session"),
      }}
      controls={
        !hideModelPicker || !modelReady ? (
          <ModelEffortMenu
            models={models}
            recentModels={recentModels}
            selectedModelId={selectedModelId}
            onModelChange={onModelChange}
            modelTriggerLabel={modelTriggerLabel}
            defaultModelOptionLabel={defaultModelOptionLabel}
            supportsReasoning={supportsReasoning}
            reasoningEffort={reasoningEffort}
            reasoningEffortConfig={reasoningEffortConfig}
            defaultEffortName={defaultEffortName}
            getReasoningEffortName={getReasoningEffortName}
            onReasoningEffortChange={onReasoningEffortChange}
            supportsVerbosity={supportsVerbosity}
            verbosity={verbosity}
            verbosityConfig={verbosityConfig}
            defaultVerbosityName={defaultVerbosityName}
            getVerbosityName={getVerbosityName}
            onVerbosityChange={onVerbosityChange}
          />
        ) : undefined
      }
    />
  );
}
