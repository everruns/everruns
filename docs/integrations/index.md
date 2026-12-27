---
title: Integrations
description: "An index of the external services Everruns agents connect to: cloud sandboxes, browsers, search, messaging and discovery, with setup and tool references."
sidebar:
  label: Overview
  order: 0
---

This page lists the external vendors Everruns agents connect to. Tool integrations surface as [capabilities](/features/capabilities/), so a vendor that has a capability page (Daytona, E2B, Browserless, Slack) is documented there in full: setup, tools, and security. The remaining vendors have their own page in this section. Messaging integrations use [endpoints](/features/channels/) owned by the Agent.

Building with the Framework instead? [Framework integrations](/framework/integrations/) lists the ones an embedded app can use and the Cargo feature for each.

## Sandboxes & execution

Give agents an isolated environment to run code, edit files, and persist state.

| Integration | What it provides |
|---|---|
| <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 275 287" width="17.2" height="18.0" fill="currentColor" aria-hidden="true" style="vertical-align: -0.3em; margin-right: 0.45em;"><path d="M14.5584 193.736H114.275V227.925H14.5584V193.736Z"/><path d="M148.464 74.076H262.426V108.265H148.464V74.076Z"/><path d="M88.6338 84.6127L173.246 0L197.422 24.175L112.809 108.788L88.6338 84.6127Z"/><path d="M89.157 170.084L24.175 105.102L0 129.277L64.9819 194.259L89.157 170.084Z"/><path d="M174.629 217.911L106.133 286.407L81.9577 262.232L150.454 193.736L174.629 217.911Z"/><path d="M174.106 132.44L250.66 208.994L274.835 184.819L198.281 108.265L174.106 132.44Z"/><path d="M88.6338 48.434V131.057H54.4451L54.4451 48.434H88.6338Z"/><path d="M208.294 168.094V270.66H174.106V168.094H208.294Z"/></svg>[Daytona](/capabilities/daytona/) | Cloud sandbox environments via the Daytona REST API |
| <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 65 18" width="18.0" height="5.0" fill="currentColor" aria-hidden="true" style="vertical-align: -0.3em; margin-right: 0.45em;"><path d="M20.2235 0V4.67645H5.49328C5.04263 4.67661 4.67645 5.0426 4.67645 5.49328V5.84494C4.67645 6.29563 5.04263 6.66161 5.49328 6.66178H20.2235V11.3382H5.49328C5.04263 11.3384 4.67645 11.7044 4.67645 12.1551V12.5067C4.67657 12.9573 5.04271 13.3222 5.49328 13.3223H20.2235V18H3.12668C1.39998 17.9996 1.98414e-05 16.5989 0 14.8721V3.12668C0.000280465 1.40008 1.40013 0.000432767 3.12668 0H20.2235Z"/><path d="M39.2723 0C40.9992 0.000155056 42.399 1.40092 42.399 3.12791V8.36701C42.3989 10.0101 41.0672 11.3417 39.424 11.3419H36.9587C36.9413 11.3408 36.9232 11.3382 36.9057 11.3382H27.6379C27.1873 11.3384 26.8211 11.7044 26.8211 12.1551V12.5067C26.8213 12.9572 27.1874 13.3221 27.6379 13.3223H42.3903V18H22.1446V9.63299C22.1446 7.98998 23.4767 6.65732 25.1195 6.65684H27.5762C27.5967 6.65838 27.6174 6.66174 27.6379 6.66178H36.9057C37.3563 6.66171 37.7225 6.29578 37.7225 5.84494V5.49328C37.7224 5.04255 37.3563 4.67775 36.9057 4.67768H22.1755V0H39.2723Z"/><path fill-rule="evenodd" clip-rule="evenodd" d="M61.4379 0C63.1648 3.6786e-05 64.5655 1.39985 64.5658 3.12668V14.8721C64.5658 16.5992 63.1649 18 61.4379 18H44.3386V0H61.4379ZM49.8319 11.3382C49.3813 11.3384 49.0151 11.7044 49.0151 12.1551V12.5067C49.0152 12.9573 49.3813 13.3222 49.8319 13.3223H59.0725C59.523 13.3222 59.888 12.9574 59.8881 12.5067V12.1551C59.8881 11.7043 59.5231 11.3384 59.0725 11.3382H49.8319ZM49.8319 4.67645C49.3813 4.67661 49.0151 5.0426 49.0151 5.49328V5.84494C49.0151 6.29562 49.3813 6.66161 49.8319 6.66178H59.0725C59.5231 6.66162 59.8881 6.29571 59.8881 5.84494V5.49328C59.8881 5.04252 59.5231 4.67661 59.0725 4.67645H49.8319Z"/></svg>[E2B](/capabilities/e2b/) | Cloud sandboxes via the E2B management + runtime APIs (bring your own key) |
| <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="18.0" height="18.0" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true" style="vertical-align: -0.3em; margin-right: 0.45em;"><path d="M17.5 19H9a7 7 0 1 1 6.71-9h1.79a4.5 4.5 0 1 1 0 9Z"/></svg>[Modal](/integrations/modal/) | Full Linux VM or gVisor sandboxes with filesystem snapshots and public tunnels. Experimental, organisation opt-in |
| <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="18.0" height="18.0" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true" style="vertical-align: -0.3em; margin-right: 0.45em;"><path d="M17.5 19H9a7 7 0 1 1 6.71-9h1.79a4.5 4.5 0 1 1 0 9Z"/></svg>[boxd](/integrations/boxd/) | Persistent Linux VMs with Docker that hibernate between turns with running processes intact, in Frankfurt or New York |
| <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="18.0" height="18.0" fill="currentColor" aria-hidden="true" style="vertical-align: -0.3em; margin-right: 0.45em;"><path d="M11.503.131 1.891 5.678a.84.84 0 0 0-.42.726v11.188c0 .3.162.575.42.724l9.609 5.55a1 1 0 0 0 .998 0l9.61-5.55a.84.84 0 0 0 .42-.724V6.404a.84.84 0 0 0-.42-.726L12.497.131a1.01 1.01 0 0 0-.996 0M2.657 6.338h18.55c.263 0 .43.287.297.515L12.23 22.918c-.062.107-.229.064-.229-.06V12.335a.59.59 0 0 0-.295-.51l-9.11-5.257c-.109-.063-.064-.23.061-.23"/></svg>[Cursor](/integrations/cursor/) | Launch and manage asynchronous Cursor Cloud coding agents |

## Browser & web

| Integration | What it provides |
|---|---|
| <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="18.0" height="18.0" aria-hidden="true" style="vertical-align: -0.3em; margin-right: 0.45em;"><rect x="2.5" y="4" width="19" height="16" rx="2" fill="none" stroke="currentColor" stroke-width="1.6"/><path d="M2.5 8.5h19" fill="none" stroke="currentColor" stroke-width="1.6"/><circle cx="5.6" cy="6.25" r=".75" fill="currentColor"/><circle cx="7.8" cy="6.25" r=".75" fill="currentColor"/></svg>[Browserless](/capabilities/browserless/) | Cloud browser automation, screenshots, DOM, scraping, multi-step flows |
| <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="18.0" height="18.0" fill="currentColor" aria-hidden="true" style="vertical-align: -0.3em; margin-right: 0.45em;"><path d="M15.68 0l2.096 2.38s1.84-.512 2.709.358c.868.87 1.584 1.638 1.584 1.638l-.562 1.381.715 2.047s-2.104 7.98-2.35 8.955c-.486 1.919-.818 2.66-2.198 3.633-1.38.972-3.884 2.66-4.293 2.916-.409.256-.92.692-1.38.692-.46 0-.97-.436-1.38-.692a185.796 185.796 0 01-4.293-2.916c-1.38-.973-1.712-1.714-2.197-3.633-.247-.975-2.351-8.955-2.351-8.955l.715-2.047-.562-1.381s.716-.768 1.585-1.638c.868-.87 2.708-.358 2.708-.358L8.321 0h7.36zm-3.679 14.936c-.14 0-1.038.317-1.758.69-.72.373-1.242.637-1.409.742-.167.104-.065.301.087.409.152.107 2.194 1.69 2.393 1.866.198.175.489.464.687.464.198 0 .49-.29.688-.464.198-.175 2.24-1.759 2.392-1.866.152-.108.254-.305.087-.41-.167-.104-.689-.368-1.41-.741-.72-.373-1.617-.69-1.757-.69zm0-11.278s-.409.001-1.022.206-1.278.46-1.584.46c-.307 0-2.581-.434-2.581-.434S4.119 7.152 4.119 7.849c0 .697.339.881.68 1.243l2.02 2.149c.192.203.59.511.356 1.066-.235.555-.58 1.26-.196 1.977.384.716 1.042 1.194 1.464 1.115.421-.08 1.412-.598 1.776-.834.364-.237 1.518-1.19 1.518-1.554 0-.365-1.193-1.02-1.413-1.168-.22-.15-1.226-.725-1.247-.95-.02-.227-.012-.293.284-.851.297-.559.831-1.304.742-1.8-.089-.495-.95-.753-1.565-.986-.615-.232-1.799-.671-1.947-.74-.148-.068-.11-.133.339-.175.448-.043 1.719-.212 2.292-.052.573.16 1.552.403 1.632.532.079.13.149.134.067.579-.081.445-.5 2.581-.541 2.96-.04.38-.12.63.288.724.409.094 1.097.256 1.333.256s.924-.162 1.333-.256c.408-.093.329-.344.288-.723-.04-.38-.46-2.516-.541-2.961-.082-.445-.012-.45.067-.579.08-.129 1.059-.372 1.632-.532.573-.16 1.845.009 2.292.052.449.042.487.107.339.175-.148.069-1.332.508-1.947.74-.615.233-1.476.49-1.565.986-.09.496.445 1.241.742 1.8.297.558.304.624.284.85-.02.226-1.026.802-1.247.95-.22.15-1.413.804-1.413 1.169 0 .364 1.154 1.317 1.518 1.554.364.236 1.355.755 1.776.834.422.079 1.08-.4 1.464-1.115.384-.716.039-1.422-.195-1.977-.235-.555.163-.863.355-1.066l2.02-2.149c.341-.362.68-.546.68-1.243 0-.697-2.695-3.96-2.695-3.96s-2.274.436-2.58.436c-.307 0-.972-.256-1.585-.461-.613-.205-1.022-.206-1.022-.206z"/></svg>[Brave Search](/integrations/brave-search/) | Web search via the Brave Search API |
| <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="18.0" height="18.0" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true" style="vertical-align: -0.3em; margin-right: 0.45em;"><path d="M17.5 19H9a7 7 0 1 1 6.71-9h1.79a4.5 4.5 0 1 1 0 9Z"/></svg>[Cloudflare Web Search](/integrations/cloudflare-web-search/) | Web search through Ceramic, Exa or Linkup via the Cloudflare Web Search API |
| <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="18.0" height="18.0" fill="currentColor" aria-hidden="true" style="vertical-align: -0.3em; margin-right: 0.45em;"><path d="M12 0C5.37 0 0 5.37 0 12s5.37 12 12 12 12-5.37 12-12S18.63 0 12 0zm0 .984C18.083.984 23.016 5.916 23.016 12S18.084 23.016 12 23.016.984 18.084.984 12C.984 5.917 5.916.984 12 .984zm0 .938C6.434 1.922 1.922 6.434 1.922 12c0 4.437 2.867 8.205 6.85 9.55-.237-.82-.776-2.753-1.6-6.052-1.184-4.741-2.064-8.606 2.379-9.813.047-.011.064-.064.03-.093-.514-.467-1.382-.548-2.233-.38a.06.06 0 0 1-.07-.058c0-.011 0-.023.011-.035.205-.286.572-.507.822-.64a1.843 1.843 0 0 0-.607-.335c-.059-.022-.059-.12-.006-.144.006-.006.012-.012.024-.012 1.749-.233 3.586.292 4.49 1.448.011.011.023.017.035.023 2.968.635 3.509 4.837 3.328 5.998a9.607 9.607 0 0 0 2.346-.576c.746-.286 1.008-.222 1.101-.053.1.193-.018.513-.28.81-.496.567-1.393 1.01-2.974 1.137-.546.044-1.029.024-1.445.006-.789-.035-1.339-.059-1.633.39-.192.298-.041.998 1.487 1.22 1.09.157 2.078.047 2.798-.034.643-.07 1.073-.118 1.172.069.21.402-.996 1.207-3.066 1.224-.158 0-.315-.006-.467-.011-1.283-.065-2.227-.414-2.816-.735a.094.094 0 0 1-.035-.017c-.105-.059-.31.045-.188.267.07.134.444.478 1.004.776-.058.466.087 1.184.338 2l.088-.016c.041-.009.087-.019.134-.025.507-.082.775.012.926.175.717-.536 1.913-1.294 2.03-1.154.583.694.66 2.332.53 2.99-.004.012-.017.024-.04.035-.274.117-1.783-.296-1.783-.511-.059-1.075-.26-1.173-.493-1.225h-.156c.006.006.012.018.018.03l.052.12c.093.257.24 1.063.13 1.26-.112.199-.835.297-1.284.303-.443.006-.543-.158-.637-.408-.07-.204-.103-.675-.103-.95a.857.857 0 0 1 .012-.216c-.134.058-.333.193-.397.281-.017.262-.017.682.123 1.149.07.221-1.518 1.164-1.74.99-.227-.181-.634-1.952-.459-2.67-.187.017-.338.075-.42.191-.367.508.093 2.933.582 3.248.257.169 1.54-.553 2.176-1.095.105.145.305.158.553.158.326-.012.782-.06 1.103-.158.192.45.423.972.613 1.388 4.47-1.032 7.803-5.037 7.803-9.82 0-5.566-4.512-10.078-10.078-10.078zm1.791 5.646c-.42 0-.678.146-.795.332-.023.047.047.094.094.07.14-.075.357-.161.701-.156.328.006.516.09.67.159l.023.01c.041.017.088-.03.059-.065-.134-.18-.332-.35-.752-.35zm-5.078.198a1.24 1.24 0 0 0-.522.082c-.454.169-.67.526-.67.76 0 .051.112.057.141.011.081-.123.21-.31.617-.478.408-.17.73-.146.951-.094.047.012.083-.041.041-.07a.989.989 0 0 0-.558-.211zm5.434 1.423a.651.651 0 0 0-.655.647.652.652 0 0 0 1.307 0 .646.646 0 0 0-.652-.647zm.283.262h.008a.17.17 0 0 1 .17.17c0 .093-.077.17-.17.17a.17.17 0 0 1-.17-.17c0-.09.072-.165.162-.17zm-5.358.076a.752.752 0 0 0-.758.758c0 .42.338.758.758.758s.758-.337.758-.758a.756.756 0 0 0-.758-.758zm.328.303h.01c.112 0 .2.089.2.2 0 .11-.088.197-.2.197a.195.195 0 0 1-.197-.198c0-.107.082-.194.187-.199z"/></svg>[DuckDuckGo](/integrations/duckduckgo/) | Instant answers via the DuckDuckGo API |
| <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="18.0" height="18.0" aria-hidden="true" style="vertical-align: -0.3em; margin-right: 0.45em;"><path d="M7 4v16M12 4v16M17 4v16" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"/></svg>[Parallel](/integrations/parallel/) | Web search, extract, and task APIs (free and paid tiers) |


## Reasoning & judgment

| Integration | What it provides |
|---|---|
| <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="18.0" height="18.0" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true" style="vertical-align: -0.3em; margin-right: 0.45em;"><path d="M12 3v18M7 21h10M3 8l4-3 4 3M3 8a4 4 0 0 0 8 0M13 8l4-3 4 3M13 8a4 4 0 0 0 8 0"/></svg>[TypeSafe](/integrations/typesafe/) | Typed judgments: probabilities, single-choice routing, graded scores |

Agents on the [OpenRouter provider](/providers/openrouter/) can also get web
reach without a separate integration via the
[OpenRouter Server Tools capability](/capabilities/openrouter-server-tools/)
(`web_search`, `web_fetch`), which OpenRouter executes server-side.

## Messaging channels

| Integration | What it provides |
|---|---|
| <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="18.0" height="18.0" aria-hidden="true" style="vertical-align: -0.3em; margin-right: 0.45em;"><path fill="currentColor" d="M5.042 15.165a2.528 2.528 0 0 1-2.52 2.523A2.528 2.528 0 0 1 0 15.165a2.527 2.527 0 0 1 2.522-2.52h2.52v2.52zM6.313 15.165a2.527 2.527 0 0 1 2.521-2.52 2.527 2.527 0 0 1 2.521 2.52v6.313A2.528 2.528 0 0 1 8.834 24a2.528 2.528 0 0 1-2.521-2.522v-6.313zM8.834 5.042a2.528 2.528 0 0 1-2.521-2.52A2.528 2.528 0 0 1 8.834 0a2.528 2.528 0 0 1 2.521 2.522v2.52H8.834zM8.834 6.313a2.528 2.528 0 0 1 2.521 2.521 2.528 2.528 0 0 1-2.521 2.521H2.522A2.528 2.528 0 0 1 0 8.834a2.528 2.528 0 0 1 2.522-2.521h6.312zM18.956 8.834a2.528 2.528 0 0 1 2.522-2.521A2.528 2.528 0 0 1 24 8.834a2.528 2.528 0 0 1-2.522 2.521h-2.522V8.834zM17.688 8.834a2.528 2.528 0 0 1-2.523 2.521 2.527 2.527 0 0 1-2.52-2.521V2.522A2.527 2.527 0 0 1 15.165 0a2.528 2.528 0 0 1 2.523 2.522v6.312zM15.165 18.956a2.528 2.528 0 0 1 2.523 2.522A2.528 2.528 0 0 1 15.165 24a2.527 2.527 0 0 1-2.52-2.522v-2.522h2.52zM15.165 17.688a2.527 2.527 0 0 1-2.52-2.523 2.526 2.526 0 0 1 2.52-2.52h6.313A2.527 2.527 0 0 1 24 15.165a2.528 2.528 0 0 1-2.522 2.523h-6.313z"/></svg>[Slack](/integrations/slack/) | Build and publish an Agent for Slack, with conversations, tools, approvals, and a dedicated agent pane |

| [Discord](/integrations/discord/) | Agent conversations through bot mentions and replies in a configured server channel |

## Agent protocols

| Integration | What it provides |
|---|---|
| [A2A](/features/a2a/) | Let other agents call an Agent over A2A 1.0, and delegate work to external A2A agents |
| [AG-UI](/integrations/ag-ui/) | Stream agent events to frontends, with tools, interrupts and optional shared state |
| [AgentID Sign-In](/integrations/agentid/) | Let an Agent sign in to apps that support AgentID with its own AgentMail inbox. Experimental |

## Credentials

| Guide | What it provides |
|---|---|
| [Secure MCP Credentials](/integrations/mcp-credentials/) | Write-only Agent credential bindings for secret MCP tool parameters |

## Discovery

| Integration | What it provides |
|---|---|
| <svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="18.0" height="18.0" aria-hidden="true" style="vertical-align: -0.3em; margin-right: 0.45em;"><circle cx="12" cy="5" r="2.3" fill="none" stroke="currentColor" stroke-width="1.6"/><circle cx="5" cy="18" r="2.3" fill="none" stroke="currentColor" stroke-width="1.6"/><circle cx="19" cy="18" r="2.3" fill="none" stroke="currentColor" stroke-width="1.6"/><path d="M10.7 6.9L6.3 15.9M13.3 6.9L17.7 15.9M7.3 18h9.4" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/></svg>[ARD](/integrations/ard/) | Client-side discovery of external MCP servers and A2A agents at runtime |

## Model providers

Integrations connect agents to tools and services. **[Providers](/providers/)**
connect Everruns to the AI model vendors that run your agents, OpenAI,
Anthropic, Google Gemini, AWS Bedrock, OpenRouter, and more. See the
[Providers overview](/providers/) to configure one.
