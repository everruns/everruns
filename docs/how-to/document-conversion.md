---
title: Document conversion and native DocLang
description: Store structured document views, configure a separate conversion service, and open versioned document evidence.
---

Knowledge keeps original bytes, a canonical text projection, Markkit IR v3 and
DocLang exchange views for supported documents. DocLang is a native input format
(`.dclg`). Markkit retains additional authored semantics and source provenance in
its IR and uses explicit extensions when exporting them to DocLang.

Open **Structured document** in a Knowledge file viewer to inspect headings,
lists, tables, formulas and document elements. Search results link to the exact
version and element. When a converter supplied page images and coordinates,
select an element to show its source page and bounds. Documents without geometry
remain valid. Session files and Memory's **Files** tab use the same native DocLang
preview. Memory recall reads DocLang content without promoting custom metadata
into notes; typed memory entries remain notes linked to evidence.

## Optional conversion service

Native supported formats work in process. For visual PDFs and images, deploy
Markkit's [document converter](https://github.com/everruns/markkit/tree/main/services/converter)
separately and configure:

```sh
DOCUMENT_CONVERTER_URL=http://document-converter:8090
DOCUMENT_CONVERTER_TOKEN=<service-credential>
DOCUMENT_CONVERTER_MODEL=500m
DOCUMENT_CONVERTER_PROFILE=<immutable-deployment-profile>
```

The profile must identify the native build, model revision, preprocessing and
serving image. A profile change creates a new derived view on subsequent ingestion
or source refresh; it does not rewrite historical views. The service endpoint and
credential belong to the deployment, and every request carries organization scope.

Uploads retain originals immediately and queue conversion. A completed job
publishes a new immutable version; retries and superseded jobs cannot overwrite
newer content. API, CPU workers, GPU queue workers and model serving scale
independently against shared PostgreSQL and S3. Only model serving reserves GPUs.
Use the service's deployment templates and pinned stack; complete its target-GPU
qualification before enabling visual conversion. The supplied templates are not
an automatic production deployment.

Originals larger than the 8 MiB extraction budget remain stored. Structured output
is also bounded to 8 MiB. Missing or oversized views report extraction state;
original downloads remain available. Representation endpoints share existing
Knowledge authorization:

```text
GET /v1/platform/knowledge/{id}/files/content?path=/invoice.dclg&version={uuid}&representation=structured
GET /v1/platform/knowledge/{id}/files/content?path=/invoice.dclg&version={uuid}&representation=doclang
```

Typed extraction continues through the Extractions service. Conversion creates
a document; extraction interprets it against a requested schema. Both can cite the
same immutable version and element location.
