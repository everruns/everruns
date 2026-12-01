import { useState } from "react";
import { act, fireEvent, render, screen } from "@testing-library/react";
import {
  ChatComposer,
  CopyButton,
  getMentionQuery,
  type ChatComposerProps,
  type ComposerLabels,
} from "../src/chat";
const labels: ComposerLabels = {
  message: "Message",
  send: "Send",
  stop: "Stop",
  attach: "Attach files",
  uploading: "Uploading",
  commands: "Available commands",
  noCommands: "No matching commands",
  participants: "Address a participant",
  noParticipants: "No participants available",
  noMatchingParticipants: "No matching participants",
  removeMention: (name) => `Remove mention of ${name}`,
  startVoice: "Start voice",
  endVoice: "End voice",
};
function Composer(props: Partial<ChatComposerProps> & { initialValue?: string }) {
  const [value, setValue] = useState(props.initialValue ?? "");
  return (
    <ChatComposer
      value={value}
      onValueChange={setValue}
      onSubmit={jest.fn()}
      canSubmit
      labels={labels}
      {...props}
    />
  );
}
beforeAll(() => {
  HTMLElement.prototype.scrollIntoView = jest.fn();
});

test("Enter sends, Shift+Enter and IME composition preserve text entry", async () => {
  const send = jest.fn();
  render(<Composer initialValue="你好" onSubmit={send} />);
  const input = screen.getByRole("textbox", { name: "Message" });
  fireEvent.keyDown(input, { key: "Enter", isComposing: true });
  fireEvent.keyDown(input, { key: "Enter", shiftKey: true });
  expect(send).not.toHaveBeenCalled();
  await act(async () => {
    fireEvent.keyDown(input, { key: "Enter" });
  });
  expect(send).toHaveBeenCalledTimes(1);
});

test("Send replaces Stop when text or an attachment can steer the active turn", () => {
  const stop = jest.fn();
  const { rerender } = render(<Composer active onStop={stop} />);
  fireEvent.click(screen.getByRole("button", { name: "Stop" }));
  expect(stop).toHaveBeenCalledTimes(1);
  fireEvent.change(screen.getByRole("textbox"), { target: { value: "Change direction" } });
  expect(screen.queryByRole("button", { name: "Stop" })).not.toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Send" })).toBeEnabled();
  rerender(<Composer active onStop={stop} value="" hasAttachments />);
  expect(screen.getByRole("button", { name: "Send" })).toBeEnabled();
});

test("unready entry disables attachments and submission but leaves model recovery available", () => {
  const send = jest.fn();
  const drop = jest.fn();
  render(
    <Composer
      disabled
      onSubmit={send}
      onAddFiles={jest.fn()}
      dropZoneProps={{ onDrop: drop }}
      controls={<button>Choose model</button>}
    />,
  );
  expect(screen.getByRole("textbox")).toBeDisabled();
  expect(screen.getByRole("button", { name: "Send" })).toBeDisabled();
  expect(screen.getByRole("button", { name: "Attach files" })).toBeDisabled();
  expect(screen.getByRole("button", { name: "Choose model" })).toBeEnabled();
  fireEvent.drop(screen.getByRole("textbox").parentElement!);
  expect(drop).not.toHaveBeenCalled();
  expect(send).not.toHaveBeenCalled();
});

const commands = [
  { name: "btw", description: "Ask a side question", source: "system" },
  { name: "review", description: "Review work", source: "skill" },
];
test("original command filtering, keyboard selection and dismissal run in the shared composer", async () => {
  const select = jest.fn();
  const send = jest.fn();
  render(
    <Composer initialValue="/" commands={commands} onCommandSelect={select} onSubmit={send} />,
  );
  const input = screen.getByRole("combobox");
  fireEvent.keyDown(input, { key: "ArrowDown" });
  const selected = screen.getByRole("option", { name: /review/ });
  expect(selected).toHaveAttribute("aria-selected", "true");
  expect(input).toHaveAttribute("aria-activedescendant", selected.id);
  await act(async () => {
    fireEvent.keyDown(input, { key: "Enter" });
  });
  expect(select).toHaveBeenCalledWith(commands[1]);
  expect(send).not.toHaveBeenCalled();
  fireEvent.change(input, { target: { value: "/bt" } });
  expect(screen.getAllByRole("option")).toHaveLength(1);
  fireEvent.keyDown(input, { key: "Escape" });
  expect(screen.queryByRole("listbox")).not.toBeInTheDocument();
  fireEvent.change(input, { target: { value: "/missing" } });
  expect(screen.getByRole("status")).toHaveTextContent("No matching commands");
});

test("autocomplete only handles keys from its own input, including with two open composers", async () => {
  const first = jest.fn();
  const second = jest.fn();
  render(
    <>
      <Composer initialValue="/" commands={commands} onCommandSelect={first} />
      <Composer initialValue="/" commands={commands} onCommandSelect={second} />
    </>,
  );
  const inputs = screen.getAllByRole("combobox");
  expect(inputs[0].getAttribute("aria-controls")).not.toEqual(
    inputs[1].getAttribute("aria-controls"),
  );
  fireEvent.keyDown(document, { key: "Enter" });
  fireEvent.keyDown(inputs[1], { key: "Enter", isComposing: true });
  expect(first).not.toHaveBeenCalled();
  expect(second).not.toHaveBeenCalled();
  await act(async () => {
    fireEvent.keyDown(inputs[1], { key: "Enter" });
  });
  expect(second).toHaveBeenCalledWith(commands[0]);
  expect(first).not.toHaveBeenCalled();
});

test("mention selection removes only the query and keeps the rest of the draft", async () => {
  const select = jest.fn();
  render(
    <Composer mentionOptions={[{ id: "writer", label: "Writer" }]} onMentionChange={select} />,
  );
  const input = screen.getByRole("combobox");
  fireEvent.change(input, { target: { value: "Ask @wr for help", selectionStart: 7 } });
  fireEvent.click(screen.getByRole("option", { name: "Writer" }));
  expect(select).toHaveBeenCalledWith({ id: "writer", label: "Writer" });
  expect(input).toHaveValue("Ask  for help");
  expect(getMentionQuery("person@example.com", 18)).toBeNull();
  expect(getMentionQuery("@writer continue", 16)).toBeNull();
  expect(getMentionQuery("ask @help", 9)).toEqual({ start: 4, end: 9, query: "help" });
});

test("backspace removes a selected mention without sending", () => {
  const select = jest.fn();
  render(<Composer selectedMention={{ id: "writer", label: "Writer" }} onMentionChange={select} />);
  fireEvent.keyDown(screen.getByRole("combobox"), { key: "Backspace" });
  expect(select).toHaveBeenCalledWith(null);
});

test("clipboard rejection is announced instead of producing an unhandled promise", async () => {
  const writeText = jest.fn().mockRejectedValue(new Error("Permission denied"));
  Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText } });
  render(
    <CopyButton
      value="Reply text"
      label="Copy message"
      copiedLabel="Copied"
      errorLabel="Copy failed"
    />,
  );
  await act(async () => {
    fireEvent.click(screen.getByRole("button", { name: "Copy message" }));
  });
  expect(writeText).toHaveBeenCalledWith("Reply text");
  expect(screen.getByRole("status")).toHaveTextContent("Copy failed");
});

test("room entry uses Ctrl/Cmd+Enter and never submits an IME confirmation", async () => {
  const { RoomComposer } = await import("../src/rooms");
  const send = jest.fn();
  render(
    <RoomComposer
      value="A room message"
      onValueChange={jest.fn()}
      onSubmit={send}
      label="Room message"
      submitLabel="Post"
    />,
  );
  const input = screen.getByRole("textbox", { name: "Room message" });
  fireEvent.keyDown(input, { key: "Enter" });
  fireEvent.keyDown(input, { key: "Enter", ctrlKey: true, isComposing: true });
  expect(send).not.toHaveBeenCalled();
  fireEvent.keyDown(input, { key: "Enter", ctrlKey: true });
  expect(send).toHaveBeenCalledTimes(1);
});
