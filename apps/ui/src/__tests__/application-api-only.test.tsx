import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { ApplicationEditor } from "@/components/applications/application-editor";
import { type Application, setApplicationStatus, updateApplication } from "@/lib/api/applications";

jest.mock("@/hooks", () => ({ usePageTitle: jest.fn() }));
jest.mock("@/hooks/use-agents", () => ({ useAgents: () => ({ data: [] }) }));
jest.mock("@/hooks/create-crud-hooks", () => ({ useOrgScopedQuery: () => ({ data: [] }) }));
jest.mock("@/providers/org-provider", () => ({
  useOrg: () => ({ currentOrg: { public_id: "org_test", role: "owner" } }),
}));
jest.mock("@/providers/locale-provider", () => ({ useUiTranslations: () => (s: string) => s }));
jest.mock("@tanstack/react-query", () => ({
  useQueryClient: () => ({ invalidateQueries: jest.fn().mockResolvedValue(undefined) }),
  useQuery: () => ({ data: undefined }),
}));
jest.mock("@/lib/api/applications", () => ({
  setApplicationStatus: jest.fn(),
  updateApplication: jest.fn(),
}));
jest.mock("@/components/applications/application-collaboration", () => ({
  ApplicationCollaboration: () => null,
}));
jest.mock("@/components/applications/application-room-settings", () => ({
  ApplicationRoomSettings: () => null,
}));
jest.mock("@/components/layout/page-layout", () => ({
  PageContainer: ({ children }: { children: React.ReactNode }) => <div>{children}</div>,
  PageBreadcrumb: () => null,
  PageMasthead: ({ title, actions }: { title: string; actions: React.ReactNode }) => (
    <>
      <h1>{title}</h1>
      {actions}
    </>
  ),
  SectionTabs: ({ onValueChange }: { onValueChange: (value: string) => void }) => (
    <button onClick={() => onValueChange("settings")}>Settings</button>
  ),
}));

const application = (status: Application["status"], apiOnly: boolean): Application => ({
  id: "application_test",
  name: "Incident workspace",
  slug: "incidents",
  description: "",
  status,
  version: 1,
  public_url: null,
  created_at: "2026-11-29T12:00:00Z",
  updated_at: "2026-11-29T12:00:00Z",
  config: {
    membership: "org_users",
    invites: [],
    show_in_sidebar: false,
    automations: false,
    api_only: apiOnly,
  },
  resources: [],
});

it.each([
  ["draft", "Publish", "published"],
  ["published", "Unpublish", "draft"],
] as const)("can change an empty API-only Application from %s", async (status, action, next) => {
  (setApplicationStatus as jest.Mock).mockResolvedValue({});
  render(<ApplicationEditor application={application(status, true)} onSaved={jest.fn()} />);
  fireEvent.click(screen.getByRole("button", { name: action }));
  await waitFor(() =>
    expect(setApplicationStatus).toHaveBeenCalledWith("application_test", next, 1),
  );
});

it("requires resources before publishing a browser Application", () => {
  render(<ApplicationEditor application={application("draft", false)} onSaved={jest.fn()} />);
  expect(screen.getByRole("button", { name: "Publish" })).toBeDisabled();
});

it("saves publisher appearance with the Application version guard", async () => {
  (updateApplication as jest.Mock).mockResolvedValue({});
  render(<ApplicationEditor application={application("draft", false)} onSaved={jest.fn()} />);
  fireEvent.click(screen.getByRole("button", { name: "Settings" }));
  fireEvent.click(screen.getByRole("combobox", { name: "Theme" }));
  fireEvent.pointerDown(await screen.findByRole("option", { name: "Everruns" }), {
    button: 0,
    pointerType: "mouse",
  });
  fireEvent.click(await screen.findByRole("option", { name: "Everruns" }));
  fireEvent.click(screen.getByRole("combobox", { name: "Color mode" }));
  fireEvent.pointerDown(await screen.findByRole("option", { name: "Dark" }), {
    button: 0,
    pointerType: "mouse",
  });
  fireEvent.click(await screen.findByRole("option", { name: "Dark" }));
  fireEvent.click(screen.getByRole("button", { name: "Save changes" }));
  await waitFor(() =>
    expect(updateApplication).toHaveBeenCalledWith(
      "application_test",
      expect.objectContaining({
        config: expect.objectContaining({ appearance: { theme: "everruns", color_mode: "dark" } }),
      }),
      1,
    ),
  );
});
