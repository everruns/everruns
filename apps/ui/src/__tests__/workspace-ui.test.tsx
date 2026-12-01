import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { FileDocument, FileWorkspace, type WorkspaceFileSource } from "@everruns/workspace-ui";
const t = (s: string) => s;

test("read-only documents expose source but cannot save or edit", () => {
  render(<FileDocument path="/notes.md" content="Known facts" t={t} />);
  expect(screen.queryByRole("button", { name: "Edit" })).not.toBeInTheDocument();
  fireEvent.click(screen.getByRole("button", { name: "Source" }));
  expect(screen.getByRole("textbox", { name: "File content" })).toHaveAttribute("readonly");
});
test("failed saves retain the draft; cancel restores persisted content", async () => {
  const save = jest.fn().mockRejectedValue(new Error("Write denied"));
  render(<FileDocument path="/notes.md" content="Saved text" t={t} onSave={save} />);
  fireEvent.click(screen.getByRole("button", { name: "Edit" }));
  fireEvent.change(screen.getByRole("textbox", { name: "File content" }), {
    target: { value: "Pending draft" },
  });
  fireEvent.click(screen.getByRole("button", { name: "Save changes" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("Write denied");
  expect(screen.getByRole("textbox")).toHaveValue("Pending draft");
  fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
  expect(screen.getByTestId("words-markdown")).toHaveTextContent("Saved text");
  expect(save).toHaveBeenCalledWith("Pending draft");
});
test("switching memory scopes discards old selection and late reads", async () => {
  let resolveOld!: (value: { content: string }) => void;
  const first: WorkspaceFileSource = {
    key: "one",
    list: async () => [{ path: "/private.md", is_directory: false }],
    read: () =>
      new Promise((resolve) => {
        resolveOld = resolve;
      }),
  };
  const second: WorkspaceFileSource = {
    key: "two",
    list: async () => [{ path: "/public.md", is_directory: false }],
    read: async () => ({ content: "Public" }),
  };
  const { rerender } = render(<FileWorkspace source={first} t={t} confirmDelete={() => false} />);
  fireEvent.click(await screen.findByRole("button", { name: "private.md" }));
  rerender(<FileWorkspace source={second} t={t} confirmDelete={() => false} />);
  fireEvent.click(await screen.findByRole("button", { name: "public.md" }));
  await screen.findByText("Public");
  resolveOld({ content: "Private" });
  await waitFor(() => expect(screen.queryByText("Private")).not.toBeInTheDocument());
});
