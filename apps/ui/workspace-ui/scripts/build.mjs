// Build an inspectable, private distribution. Publishing requires a separate review.
import { execFileSync } from "node:child_process";
import { readFile, writeFile, readdir, rm, copyFile } from "node:fs/promises";
import { fileURLToPath } from "node:url";
import { dirname, join } from "node:path";
const root = dirname(dirname(fileURLToPath(import.meta.url)));
const output = join(root, ".package");
await rm(output, { recursive: true, force: true });
execFileSync("tsc", ["-p", join(root, "tsconfig.build.json")], { cwd: root, stdio: "inherit" });
// TypeScript leaves bundler-style relative imports extensionless. The packed output
// also works in native ESM consumers; declarations resolve to the same module graph.
for (const name of await readdir(join(output, "dist"))) {
  if (!/\.(js|ts)$/.test(name)) continue;
  const path = join(output, "dist", name);
  const text = await readFile(path, "utf8");
  await writeFile(
    path,
    text.replace(
      /(from\s+["']|import\s*\(["'])(\.\/[^"']+)(["'])/g,
      (match, prefix, specifier, quote) =>
        /\.(js|css)$/.test(specifier) ? match : `${prefix}${specifier}.js${quote}`,
    ),
  );
}
for (const file of ["styles.css", "markdown.css"])
  await copyFile(join(root, "src", file), join(output, "dist", file));
const manifest = JSON.parse(await readFile(join(root, "package.json"), "utf8"));
manifest.exports = Object.fromEntries(
  Object.entries(manifest.exports).map(([key, target]) => [
    key,
    target.endsWith(".css")
      ? target.replace("/src/", "/dist/")
      : {
          types: target.replace("/src/", "/dist/").replace(/\.tsx?$/, ".d.ts"),
          import: target.replace("/src/", "/dist/").replace(/\.tsx?$/, ".js"),
        },
  ]),
);
manifest.files = ["dist", "README.md", "LICENSE"];
delete manifest.scripts;
delete manifest.devDependencies;
await writeFile(join(output, "package.json"), JSON.stringify(manifest, null, 2) + "\n");
await copyFile(join(root, "README.md"), join(output, "README.md"));
await copyFile(join(root, "LICENSE"), join(output, "LICENSE"));
console.log("Built private package in .package/ (JavaScript, declarations and CSS).");
