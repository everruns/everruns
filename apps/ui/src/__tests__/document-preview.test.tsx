import { fireEvent, render, screen } from "@testing-library/react";
import { DocumentPreview, parseDocLang } from "@/components/files/document-preview";

describe("structured document viewer", () => {
  it("renders native DocLang with inert links, metadata and external images", () => {
    const representation = parseDocLang(
      `<doclang><text><custom><private>HIDDEN</private></custom><href uri="javascript:alert(1)"/>Visible &lt;script&gt;alert(1)&lt;/script&gt;</text><picture><src uri="https://tracker.invalid/image"/><caption>Figure one</caption></picture></doclang>`,
    );
    const { container } = render(<DocumentPreview representation={representation} />);
    expect(screen.getByText(/Visible/)).toBeInTheDocument();
    expect(container.querySelector("script, a, img")).toBeNull();
    expect(container.textContent).not.toContain("HIDDEN");
    expect(screen.getAllByText("Figure one")).toHaveLength(1);
  });
  it("retains every picture and table caption", () => {
    const representation = parseDocLang(
      `<doclang><picture><caption>First caption</caption><caption>Second caption</caption></picture><table><caption>Table caption</caption><fcel/>Cell<nl/></table></doclang>`,
    );
    render(<DocumentPreview representation={representation} />);
    for (const caption of ["First caption", "Second caption", "Table caption"])
      expect(screen.getAllByText(caption)).toHaveLength(1);
  });
  it("renders the sparse element shape emitted by Rust serde", () => {
    render(
      <DocumentPreview
        representation={{
          document: {
            ir_version: 3,
            nodes: [
              {
                Element: {
                  name: "doclang",
                  id: "e1",
                  children: [
                    {
                      Element: {
                        name: "heading",
                        id: "e2",
                        children: [{ Text: "Sparse heading" }],
                      },
                    },
                    { Element: { name: "text", id: "e3", children: [{ Text: "Sparse body" }] } },
                  ],
                },
              },
            ],
          },
        }}
      />,
    );
    expect(screen.getByRole("heading", { name: "Sparse heading" })).toBeInTheDocument();
    expect(screen.getByText("Sparse body")).toBeInTheDocument();
  });
  it("rejects DTDs, malformed XML and excessive depth", () => {
    expect(() => parseDocLang(`<!DOCTYPE doclang><doclang/>`)).toThrow();
    expect(() => parseDocLang(`<doclang><text></doclang>`)).toThrow();
    expect(() =>
      parseDocLang(`<doclang>${"<group>".repeat(130)}x${"</group>".repeat(130)}</doclang>`),
    ).toThrow();
  });
  it("renders merged table cells and nested check lists", () => {
    const representation = parseDocLang(
      `<doclang><table><ched/>Heading<lcel/><nl/><fcel/>A<fcel/>B<nl/></table><list><ldiv><marker><checkbox class="selected"/></marker></ldiv><text>Task</text><list><ldiv/><text>Nested</text></list></list></doclang>`,
    );
    render(<DocumentPreview representation={representation} />);
    expect(screen.getByRole("columnheader", { name: "Heading" })).toHaveAttribute("colspan", "2");
    expect(screen.getByRole("cell", { name: "A" })).toBeInTheDocument();
    expect(screen.getByText("Nested")).toBeInTheDocument();
    expect(screen.getByRole("checkbox")).toBeChecked();
  });
  it("uses declared resolution for an authorized source-page overlay", () => {
    const representation = parseDocLang(
      `<doclang><head><default_resolution width="1000" height="2000"/></head><text><location value="100"/><location value="200"/><location value="500"/><location value="1000"/>Total 42</text></doclang>`,
    );
    const { container } = render(
      <DocumentPreview
        representation={representation}
        pageUrl={(page) => `/authorized/pages/${page}`}
      />,
    );
    fireEvent.click(screen.getByRole("button", { name: "Original page" }));
    expect(screen.getByRole("img")).toHaveAttribute("src", "/authorized/pages/1");
    expect(container.querySelector(".pointer-events-none")).toHaveStyle({
      left: "10%",
      top: "10%",
      width: "40%",
      height: "40%",
    });
  });
});
