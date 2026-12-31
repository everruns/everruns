---
title: Browserless
description: Headless browser automation through Browserless for screenshots, DOM reading, scraping, page interaction, and persistent sessions for login-protected pages.
appliesTo: [framework, platform]
---

> **Status:** Experimental. No feature flag: adding the capability and a Browserless connection is the opt-in. It may change in future releases.

## Framework

Enable the `browserless` Cargo feature and bind application-owned services with `.browserless(credentials)`. See [Framework services](/framework/native-services/) for credentials, persistence and a complete real-model example. The remaining setup sections describe the hosted Platform.


<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="52.0" height="52.0" aria-hidden="true" style="float: right; margin-left: 16px;"><rect x="2.5" y="4" width="19" height="16" rx="2" fill="none" stroke="currentColor" stroke-width="1.6"/><path d="M2.5 8.5h19" fill="none" stroke="currentColor" stroke-width="1.6"/><circle cx="5.6" cy="6.25" r=".75" fill="currentColor"/><circle cx="7.8" cy="6.25" r=".75" fill="currentColor"/></svg>

| | |
|---|---|
| **ID** | `browserless` |
| **Category** | Browser |
| **Features** | None |
| **Dependencies** | [`session_storage`](/capabilities/session-storage/) |

Cloud browser automation powered by [Browserless](https://www.browserless.io/). Agents can navigate pages, take screenshots, read rendered DOM content, scrape structured data, and interact with pages using click, type, keyboard, mouse, and touch events.

## Set up

1. In the [Browserless Dashboard](https://www.browserless.io/account/home), open **API Keys** in your account settings and copy your API token.
2. In Everruns, open **Settings** > **Connections**, find **Browserless**, select **Connect**, and paste the token.

Once connected, agents with the **[Experimental] Browserless** capability can use the tools below.

## Two operating modes

**Stateless (default).** Each tool call opens a fresh browser that is destroyed after the response. Nothing persists between calls, and no cleanup is needed. Use it for one-shot screenshots or scraping.

**Persistent session (CDP).** `browserless_open_browser` creates a browser over the Chrome DevTools Protocol that stays alive between tool calls, keeping login state, cookies, and navigation history. Tools use the persistent browser automatically when one is active. A persistent browser expires after 60 seconds of inactivity by default; call `browserless_close_browser` when done for immediate cleanup.

Both modes connect over the Chrome DevTools Protocol, so the Browserless token needs WebSocket (CDP) access. A Browserless cloud token without it falls back to the Browserless REST API for the stateless tools; see [Security](#security).

A typical flow for a login-protected page:

1. `browserless_open_browser` with the login page URL.
2. `browserless_interact` to fill credentials and submit the form.
3. `browserless_navigate` to browse authenticated pages.
4. `browserless_screenshot` to capture the authenticated page state.
5. `browserless_close_browser` to release resources.

## Saved logins

A sign-in can outlive the browser. `browserless_save_login` stores the persistent browser's cookies, plus the local storage of the page it has open, as a named login in your Browserless account. A later session passes that name as `login` to `browserless_open_browser` and starts signed in, without typing the password again.

Logins belong to the Browserless account of the connection the agent uses. With a personal Browserless connection, they are yours. A login you create in the Browserless dashboard, where you sign in through a remote browser yourself (handy for MFA or a CAPTCHA), works the same way. `browserless_list_logins` shows their names and counts, never the cookie values.

A typical flow:

1. `browserless_open_browser` with the login page URL, then sign in with `browserless_interact`.
2. `browserless_save_login` with a name such as `github-work`.
3. In a later session: `browserless_open_browser` with `login: "github-work"` and the page URL.

Cookies apply to every site in the login. A site's local storage is written on the first page load of that site in the same `browserless_open_browser` call, so pass `url` when the site keeps its sign-in there. A saved login is as sensitive as the password it replaces: anyone whose agent uses the same Browserless connection can open it. Browserless deletes a login that goes unused for a year.

## Tools

### `browserless_open_browser`

Open a persistent browser session via CDP.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `url` | string | no | Initial URL to navigate to |
| `timeout_ms` | integer | no | How long the browser stays alive between calls (default: 60000) |
| `login` | string | no | Name of a saved login to restore before the first page loads |

### `browserless_close_browser`

Close the persistent browser session and release resources. Takes no parameters.

### `browserless_save_login`

Save the persistent browser's sign-in as a named login. Saving under an existing name replaces it.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `name` | string | yes | Up to 255 characters, no spaces or `/ ? # % &` |

### `browserless_list_logins`

List the saved logins in the connection's Browserless account: name, cookie and site counts, and last change. Takes no parameters.

### `browserless_navigate`

Navigate to a URL and return page metadata (title, links, headings, meta tags).

| Parameter | Type | Required | Description |
|---|---|---|---|
| `url` | string | yes | The URL to navigate to |
| `wait_for_selector` | string | no | Wait for this CSS selector to appear |
| `wait_for_timeout` | integer | no | Wait this many milliseconds after page load |

### `browserless_screenshot`

Take a PNG screenshot of a page. Returns base64-encoded image data.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `url` | string | yes | The URL to screenshot |
| `full_page` | boolean | no | Capture the full scrollable page (default: true) |
| `selector` | string | no | CSS selector to screenshot a specific element |
| `wait_for_selector` | string | no | Wait for this CSS selector before taking screenshot |
| `wait_for_timeout` | integer | no | Wait this many milliseconds before taking screenshot |

### `browserless_content`

Get the fully rendered HTML content (DOM) of a page, including JavaScript-rendered content.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `url` | string | yes | The URL to read |
| `wait_for_selector` | string | no | Wait for this CSS selector before reading content |
| `wait_for_timeout` | integer | no | Wait this many milliseconds before reading content |
| `best_attempt` | boolean | no | Continue even if async events fail or time out (default: false) |

### `browserless_scrape`

Extract structured data from a page using CSS selectors. Returns JSON with matched elements.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `url` | string | yes | The URL to scrape |
| `elements` | array | yes | Array of `{selector}` objects to extract |
| `wait_for_selector` | string | no | Wait for this CSS selector before scraping |
| `wait_for_timeout` | integer | no | Wait this many milliseconds before scraping |

### `browserless_interact`

Navigate to a URL, then perform a sequence of actions.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `url` | string | yes | The initial URL to navigate to |
| `steps` | array | yes | Ordered list of interaction steps |
| `return_screenshot` | boolean | no | Return a base64 screenshot after all steps (default: false) |
| `return_content` | boolean | no | Return DOM content after all steps (default: false). With both flags true, both are returned; with neither, DOM content is returned |

**Supported step actions:**

| Action | Key Parameters | Description |
|---|---|---|
| `click` | `selector` or `x`,`y` | Click element or coordinates |
| `type` | `selector`, `value` | Type text into input field |
| `keyboard` | `key` | Press a key (Enter, Tab, Escape, etc.) |
| `mouse_move` | `x`, `y` | Move mouse to coordinates |
| `touch` | `selector` | Tap element (mobile touch simulation) |
| `scroll` | `value` | Scroll page by pixel amount |
| `wait` | `wait_ms` | Wait for milliseconds |
| `wait_for_selector` | `selector`, `wait_ms` | Wait for element to appear |
| `navigate` | `value` | Navigate to a different URL |

## Uses

- **Accessibility testing**: navigate pages, read the DOM, check ARIA attributes and heading structure.
- **Regression testing and visual QA**: take before and after screenshots and verify content after changes.
- **Login flows**: authenticate in a persistent session and test protected pages.
- **Web scraping**: extract structured data from a website.

## Security

- API tokens are encrypted at rest (AES-256-GCM envelope encryption).
- Browser sessions are isolated on Browserless servers.
- The browser has no network access of its own. Everruns makes every request the page makes, including each redirect hop, scripts, and images. Private, loopback, link-local, and cloud metadata addresses are refused, both as URLs and as DNS answers, and the session's network access list applies to every request. A blocked page load returns an error, never the page.
- WebSockets and other connections a page opens outside HTTP requests are refused.
- A relayed response is limited to 10 MB.
- The REST fallback for Browserless cloud tokens without CDP access runs in Browserless' network and checks only the URL you pass. A self-hosted Browserless never falls back.
- CDP session state stores only the WebSocket endpoint (no secrets), scoped per session.
- Large DOM responses are truncated to 100KB to prevent context flooding.

## See also

- [Browserless documentation](https://docs.browserless.io/)
- [Integrations](/integrations/): every vendor integration.
- [Capabilities Overview](/capabilities/)
