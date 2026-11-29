import { fireEvent, render, screen } from "@testing-library/react";
import { ChatSwitcher } from "@/components/chat/chat-switcher";
import type { Session } from "@/lib/api/types";

jest.mock("next/link", () => ({
  __esModule: true,
  default: ({
    children,
    prefetch: _prefetch,
    ...props
  }: React.AnchorHTMLAttributes<HTMLAnchorElement> & { prefetch?: boolean }) => (
    <a {...props}>{children}</a>
  ),
}));
jest.mock("@/hooks/use-chat-threads", () => ({
  useChatThreads: () => ({
    threads: [
      { id: "main", title: "Chat", tags: ["chat"] },
      { id: "side", title: "Pricing wording", tags: ["chat"] },
    ] as Session[],
  }),
}));
it("lists chats only and switches between them", async () => {
  const onSelectChat = jest.fn();
  render(
    <ChatSwitcher
      mainChatId="main"
      activeChatId="main"
      onSelectChat={onSelectChat}
      onNewChat={jest.fn()}
    />,
  );
  const trigger = screen.getByRole("button", { name: "Switch chat" });
  expect(trigger).toHaveTextContent("Main chat");
  fireEvent.click(trigger);
  await screen.findByRole("menu");
  // A chat's threads have one list, Threads · N in the chat header.
  expect(screen.queryByText("Threads of this chat")).not.toBeInTheDocument();
  // Main chat is listed once, at the top, not again among side chats.
  expect(screen.getAllByRole("menuitem", { name: /Main chat|^Chat$/ })).toHaveLength(1);
  fireEvent.click(screen.getByRole("menuitem", { name: "Pricing wording" }));
  expect(onSelectChat).toHaveBeenCalledWith("side");
});

it("starts a new side chat beside the page instead of opening full-screen Chat", async () => {
  const onNewChat = jest.fn();
  render(
    <ChatSwitcher
      mainChatId="main"
      activeChatId="side"
      onSelectChat={jest.fn()}
      onNewChat={onNewChat}
    />,
  );
  fireEvent.click(screen.getByRole("button", { name: "Switch chat" }));
  await screen.findByRole("menu");
  const item = screen.getByRole("menuitem", { name: "New side chat" });
  expect(item).not.toHaveAttribute("href");
  fireEvent.click(item);
  expect(onNewChat).toHaveBeenCalledTimes(1);
});

it("names the new side chat while it is an unsent draft", () => {
  render(
    <ChatSwitcher
      mainChatId="main"
      activeChatId="side"
      drafting
      onSelectChat={jest.fn()}
      onNewChat={jest.fn()}
    />,
  );
  expect(screen.getByRole("button", { name: "Switch chat" })).toHaveTextContent("New side chat");
});
