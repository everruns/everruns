import { fireEvent, render, screen } from "@testing-library/react";
import { ChatErrorBoundary } from "@/components/chat-mode/chat-error-boundary";
import { api } from "@/lib/api/client";
import { resetClientErrorReports } from "@/lib/api/client-errors";
import { LocaleProvider } from "@/providers/locale-provider";

jest.mock("@/lib/api/client", () => ({
  api: { post: jest.fn() },
}));

const post = api.post as jest.Mock;

let broken = true;
function Conversation() {
  if (broken) throw new TypeError("Cannot read properties of undefined (reading 'localeCompare')");
  return <p>conversation</p>;
}

function renderInPage(resetKey: string) {
  return (
    <LocaleProvider>
      <p>page content</p>
      <ChatErrorBoundary resetKey={resetKey}>
        <Conversation />
      </ChatErrorBoundary>
    </LocaleProvider>
  );
}

beforeEach(() => {
  broken = true;
  post.mockReset().mockResolvedValue({ data: null });
  resetClientErrorReports();
  jest.spyOn(console, "error").mockImplementation(() => {});
});

afterEach(() => {
  jest.restoreAllMocks();
});

it("keeps a chat render error inside the chat and leaves the page up", () => {
  render(renderInPage("chat_a"));

  expect(screen.getByText("page content")).toBeInTheDocument();
  expect(screen.getByRole("alert")).toHaveTextContent("This chat couldn't be shown");
});

it("reports the caught error to the server log with its stacks", () => {
  render(renderInPage("chat_a"));

  expect(post).toHaveBeenCalledTimes(1);
  const [path, body] = post.mock.calls[0];
  expect(path).toBe("/v1/platform/user/client-errors");
  expect(body).toMatchObject({
    boundary: "chat",
    message: "TypeError: Cannot read properties of undefined (reading 'localeCompare')",
    path: "/",
  });
  expect(body.stack).toContain("Conversation");
  expect(body.component_stack).toContain("Conversation");
});

it("sends one report for a repeated error", () => {
  const { rerender } = render(renderInPage("chat_a"));
  fireEvent.click(screen.getByRole("button", { name: "Try again" }));
  rerender(renderInPage("chat_a"));

  expect(screen.getByRole("alert")).toBeInTheDocument();
  expect(post).toHaveBeenCalledTimes(1);
});

it("shows the chat again after Try again once it renders", () => {
  render(renderInPage("chat_a"));
  broken = false;
  fireEvent.click(screen.getByRole("button", { name: "Try again" }));

  expect(screen.getByText("conversation")).toBeInTheDocument();
  expect(screen.queryByRole("alert")).not.toBeInTheDocument();
});

it("clears the error when another chat opens", () => {
  const { rerender } = render(renderInPage("chat_a"));
  broken = false;
  rerender(renderInPage("chat_b"));

  expect(screen.getByText("conversation")).toBeInTheDocument();
});
