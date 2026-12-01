const nextJest = require("next/jest");

const createJestConfig = nextJest({
  dir: "./",
});

/** @type {import('jest').Config} */
const customJestConfig = {
  setupFilesAfterEnv: ["<rootDir>/jest.setup.js"],
  testEnvironment: "jest-environment-jsdom",
  moduleNameMapper: {
    "^@everruns/workspace-ui$": "<rootDir>/workspace-ui/src/index.ts",
    "^@everruns/workspace-ui/markdown$": "<rootDir>/workspace-ui/src/markdown.tsx",
    "^@everruns/generative-ui/(mcp-apps|mcp-app-frame)$": "<rootDir>/generative-ui/src/$1",
    "^@/(.*)$": "<rootDir>/src/$1",
    "^streamdown$": "<rootDir>/node_modules/streamdown/dist/index.js",
    "^@pierre/words/(react|highlights|mermaid)$": "<rootDir>/src/test-mocks/pierre-words.tsx",
    "^@pierre/highlights/themes/.*$": "<rootDir>/src/test-mocks/pierre-theme.ts",
    "^@pierre/words/styles\\.css$": "<rootDir>/src/test-mocks/empty.css",
  },
  testPathIgnorePatterns: [
    "<rootDir>/generative-ui/tests/",
    "<rootDir>/workspace-ui/tests/.*\\.test\\.mjs$",
    "<rootDir>/node_modules/",
    "<rootDir>/.next/",
    "<rootDir>/e2e/",
  ],
  modulePathIgnorePatterns: ["<rootDir>/.next/", "<rootDir>/workspace-ui/.package/"],
  // Transform ES modules from react-markdown, streamdown, RJSF, and their dependencies.
  // First pattern handles pnpm's isolated layout (.pnpm/<spec>/node_modules/<pkg>);
  // second handles flat/hoisted layouts. The negative lookahead carves the
  // shared allowlist; the `(?!\\.pnpm/)` guard prevents the second pattern from
  // matching at the outer /node_modules/ of an isolated path.
  transformIgnorePatterns: (() => {
    const allow =
      "(react-markdown|streamdown|pele|@rjsf/.*|@x0k/json-schema-merge|shiki|@shikijs/.*|rehype-harden|remark-gfm|unified|bail|is-plain-obj|trough|vfile|vfile-message|unist-util-stringify-position|mdast-util-from-markdown|mdast-util-to-string|micromark|decode-named-character-reference|character-entities|mdast-util-gfm|mdast-util-gfm-autolink-literal|mdast-util-gfm-footnote|mdast-util-gfm-strikethrough|mdast-util-gfm-table|mdast-util-gfm-task-list-item|micromark-extension-gfm|micromark-extension-gfm-autolink-literal|micromark-extension-gfm-footnote|micromark-extension-gfm-strikethrough|micromark-extension-gfm-table|micromark-extension-gfm-tagfilter|micromark-extension-gfm-task-list-item|ccount|escape-string-regexp|markdown-table|unist-util-visit|unist-util-visit-parents|unist-util-is|space-separated-tokens|comma-separated-tokens|property-information|hast-util-whitespace|remark-parse|remark-rehype|hast-util-to-jsx-runtime|estree-util-is-identifier-name|devlop|hast-util-from-parse5|hastscript|web-namespaces|zwitch|html-url-attributes|mdast-util-to-hast|unist-util-position|trim-lines|micromark-util-.*)/";
    return [
      `/node_modules/\\.pnpm/[^/]+/node_modules/(?!${allow})`,
      `/node_modules/(?!\\.pnpm/)(?!${allow})`,
    ];
  })(),
};

module.exports = createJestConfig(customJestConfig);
