---
title: Knowledge keeps native structured document views
description: Knowledge retains DocLang and structured document views with versioned citations, a shared viewer and an optional separate CPU and GPU conversion service.
date: "2026-11-30"
kind: feature
significance: notable
products: [platform]
surfaces: [ui, api, operations]
links:
  docs: [/how-to/document-conversion/, /capabilities/knowledge/]
---

[Knowledge](/capabilities/knowledge/) keeps structured document views alongside original bytes and extracted
text. Native DocLang files retain headings, lists, merged tables, formulas and
source locations. Search links open the cited version and document element after
a file changes. Session files and Memory evidence use the same DocLang viewer.

[Deploy the optional converter](/how-to/document-conversion/) separately to run CPU parsing and GPU inference in
independent pools. Conversion jobs retain originals and publish a new immutable
view on completion. The serving stack is pinned; visual conversion requires
qualification on the deployment's GPU host before enabling it. Typed extraction
continues through the existing Extractions service.

```sh
DOCUMENT_CONVERTER_URL=http://document-converter:8090
DOCUMENT_CONVERTER_MODEL=500m
```
