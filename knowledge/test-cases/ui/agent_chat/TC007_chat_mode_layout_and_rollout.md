---
type: Test Case
title: "TC007: Chat first and Classic layouts"
description: "Verify the layout preference, landing on Overview, the splitter, the navigation rail, full screen, browser back and forward, keyboard shortcuts, persistent Chat/page state and pane-scoped Agent sheets."
tags: [ui, test-case, agents, platform-chat]
---

# TC007: Chat first and Classic layouts

## Preconditions

- Any test organization; no feature needs enabling.
- Editable Agent; desktop and narrow viewports; light and dark themes.

## Steps

1. Sign in as a person who never picked a layout and open `/`: Classic is the default and
   lands on full-screen Main chat. Switch the profile menu's layout to **Chat first** and
   open `/`: the app lands on Overview with Main chat on the left and the navigation rail on
   the right.
2. The divider between chat and page is visible without hovering: a bordered gutter with a
   grip. Hover it: the line and grip turn primary. Drag it, double-click it
   and use the arrow keys after focusing it. The chat stays at least 360 px and the page at
   least 480 px. Reload: the width is kept. Drag the chat to the right edge: `/chats` opens.
3. In the rail, hover and keyboard-focus icons: tooltips name each page. Overview shows its
   count. Open **System and settings**: system pages and Settings are listed. Expand the
   rail with »: the full sidebar appears without the Chat section; « collapses it and the
   choice survives a reload. Hidden or restricted pages appear in neither form.
4. Open the profile avatar at the bottom of the rail: profile, organization, theme, layout
   and sign out are there.
5. Open an Agent and type a Chat composer draft. Press Command/Ctrl-Shift-J (or
   **Full screen**): the conversation goes full screen at `/chats` with the draft intact.
   Press it again (or **Show beside page**): the Agent returns and the draft is still there.
   Command/Ctrl-J focuses the composer without leaving the page.
6. Switch to a side chat with **Main chat ▾**: the page stays. Open a thread from the chat:
   it replaces the chat in the same column with **‹ Threads**; the Agent page and address
   stay. **‹ Threads** then **‹ <chat>** return to the chat. With the thread open, press
   **Full screen**: the address is `/chats/{chat}/threads/{thread}` and the thread sits
   beside the chat; **Show beside page** brings the same chat and thread back beside the
   Agent. Open an old `/threads/{id}` link: it lands on the thread's address inside its chat.
7. With an Agent sheet (Network access or Branding) open, confirm the sheet and its backdrop
   stay inside the page pane and Chat remains interactive.
8. Switch the profile menu's layout to **Classic**. The left sidebar returns with Main chat
   and side chats; the rail and splitter are gone. Command/Ctrl-J opens full-screen chat and, with the composer focused, returns to the page.
   Reload `/` in Classic: it lands on full-screen Main chat. The setting is the same on
   Profile → Appearance and after signing in on another device.
9. In Classic, set **Chat in Classic** to **Floating** (Profile → Appearance or the profile
   menu). On an Agent, **Chat ⌘J** opens a card over the page; drag its grip, resize it from
   the top-left corner, reload: position and size are kept. The page under it stays usable.
   Ask for a page edit: the draft is marked on the page and saved with the page's buttons.
   Cmd/Ctrl-J hides and shows it; Cmd/Ctrl-Shift-J goes full screen and back.
10. Switch to **Docked** from the card header: Chat moves to a right column with a visible
   divider; drag and arrow keys resize it, and the page keeps at least 480 px. Sign in on
   another browser: the same Classic chat option applies.
11. At 390 px, both layouts show one pane at a time with the mobile navigation drawer.
12. Repeat key steps in dark mode.

## Expected result

- The layout follows the person, not the organization; Classic is the default and a choice
  survives sign-out, other browsers and other devices.
- No width transitions; nothing remounts when moving between layouts.
- Every full-screen change is a browser history step. Beside a page the page owns history:
  switching chats and opening threads there keep Chat in place without a history step.
- Drawers affect only the page pane; hidden navigation does not retain keyboard focus.
