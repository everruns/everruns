import { redirect } from "next/navigation";

// A thread has one address, inside the chat that started it
// (knowledge/ui/chat-mode.md). Old /threads links land on /chats/{thread},
// which the chat workspace replaces with /chats/{chat}/threads/{thread}.
export default async function ThreadPage({ params }: { params: Promise<{ threadId: string }> }) {
  const { threadId } = await params;
  redirect(`/chats/${threadId}`);
}
