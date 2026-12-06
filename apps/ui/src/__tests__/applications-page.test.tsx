import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import ApplicationsPage from "@/app/(main)/applications/page";
import type { Application } from "@/lib/api/applications";
import { createApplication } from "@/lib/api/applications";

const mockPush = jest.fn();
let mockApplications: Application[] = [];
let mockRole = "owner";
let mockError: Error | null = null;
jest.mock("next/navigation", () => ({ useRouter: () => ({ push: mockPush }) }));
jest.mock("@/hooks", () => ({ usePageTitle: jest.fn() }));
jest.mock("@/hooks/use-applications", () => ({
  useApplications: () => ({ data: mockApplications, error: mockError }),
}));
jest.mock("@/providers/org-provider", () => ({
  useOrg: () => ({ currentOrg: { public_id: "org_test", role: mockRole } }),
}));
jest.mock("@/providers/locale-provider", () => ({ useUiTranslations: () => (s: string) => s }));
jest.mock("@/lib/api/applications", () => ({ createApplication: jest.fn() }));
jest.mock("@/components/layout/page-layout", () => ({
  PageContainer: ({ children }: { children: React.ReactNode }) => <div>{children}</div>,
  PageBreadcrumb: () => null,
  PageControlStrip: ({ children }: { children: React.ReactNode }) => <div>{children}</div>,
  PageMain: ({ children }: { children: React.ReactNode }) => <div>{children}</div>,
  EmptyState: jest.requireActual("@/components/layout/page-layout").EmptyState,
  SectionTabs: jest.requireActual("@/components/layout/page-layout").SectionTabs,
  PageMasthead: ({ title, actions }: { title: string; actions: React.ReactNode }) => (
    <>
      <h1>{title}</h1>
      {actions}
    </>
  ),
}));

beforeEach(() => {
  mockApplications = [];
  mockRole = "owner";
  mockError = null;
  jest.clearAllMocks();
});

const published: Application = {
  id: "application_studio",
  name: "Content Studio",
  slug: "content-studio",
  description: "Plan a launch campaign",
  status: "published",
  version: 1,
  config: { membership: "org_users", invites: [], show_in_sidebar: true, automations: false },
  resources: [
    { kind: "chat", name: "Writer", slug: "writer", resource_id: "chat_writer", writable: false },
    {
      kind: "room",
      name: "Editorial",
      slug: "editorial",
      resource_id: "room_editorial",
      writable: false,
    },
    {
      kind: "memory",
      name: "Handbook",
      slug: "handbook",
      resource_id: "mem_handbook",
      writable: false,
    },
  ],
  public_url: "https://content-studio.example.test",
  created_at: "",
  updated_at: "",
};

it("filters by status and searches names, stable names and descriptions", () => {
  mockApplications = [
    published,
    {
      ...published,
      id: "draft",
      name: "Research",
      slug: "research-lab",
      description: "Interview synthesis",
      status: "draft",
      public_url: null,
    },
    { ...published, id: "archive", name: "Old studio", slug: "old-studio", status: "archived" },
  ];
  render(<ApplicationsPage />);
  fireEvent.click(screen.getByRole("tab", { name: "Draft" }));
  expect(screen.getByRole("link", { name: "Research" })).toBeVisible();
  expect(screen.queryByRole("link", { name: "Content Studio" })).not.toBeInTheDocument();
  fireEvent.change(screen.getByRole("searchbox", { name: "Search applications" }), {
    target: { value: "INTERVIEW" },
  });
  expect(screen.getByRole("link", { name: "Research" })).toBeVisible();
  fireEvent.change(screen.getByRole("searchbox"), { target: { value: "content-studio" } });
  expect(screen.getByText("No applications match your filters.")).toBeVisible();
  fireEvent.click(screen.getByRole("button", { name: "Clear filters" }));
  expect(screen.getByRole("link", { name: "Content Studio" })).toBeVisible();
  fireEvent.change(screen.getByRole("searchbox"), { target: { value: "research-lab" } });
  expect(screen.getByRole("link", { name: "Research" })).toBeVisible();
});

it("opens only published applications and hides editing actions from members", () => {
  mockRole = "member";
  mockApplications = [
    published,
    { ...published, id: "archive", name: "Old studio", status: "archived" },
  ];
  render(<ApplicationsPage />);
  expect(screen.getAllByRole("link", { name: "Open application" })).toHaveLength(1);
  expect(screen.getByRole("link", { name: "Open application" })).toHaveAttribute(
    "href",
    published.public_url,
  );
  expect(screen.queryByRole("link", { name: "Edit" })).not.toBeInTheDocument();
  expect(screen.getByRole("button", { name: "New application" })).toBeDisabled();
  expect(screen.getAllByText("Organization users")).toHaveLength(2);
});

it("shows a load error without claiming the organization has no applications", () => {
  mockError = new Error("Unavailable");
  render(<ApplicationsPage />);
  expect(screen.getByRole("alert")).toHaveTextContent("Could not load applications");
  expect(screen.queryByText("Your first application starts here")).not.toBeInTheDocument();
});

it("creates an Application from the submit button and retains a manually chosen stable name", async () => {
  (createApplication as jest.Mock).mockResolvedValue({ id: "application_test" });
  render(<ApplicationsPage />);
  fireEvent.click(screen.getByRole("button", { name: "New application" }));
  fireEvent.change(screen.getByLabelText("Name"), { target: { value: "Content Studio" } });
  expect(screen.getByLabelText(/URL slug/)).toHaveValue("content-studio");
  fireEvent.change(screen.getByLabelText(/URL slug/), { target: { value: "editorial-studio" } });
  fireEvent.change(screen.getByLabelText("Name"), { target: { value: "Editorial Team" } });
  fireEvent.click(screen.getByRole("button", { name: "Create application" }));
  await waitFor(() =>
    expect(createApplication).toHaveBeenCalledWith(
      expect.objectContaining({
        name: "Editorial Team",
        slug: "editorial-studio",
        config: expect.objectContaining({ membership: "org_users" }),
      }),
    ),
  );
  await waitFor(() => expect(mockPush).toHaveBeenCalledWith("/applications/application_test"));
});
