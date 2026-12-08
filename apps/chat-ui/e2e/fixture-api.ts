// Rendering fixture only. Consumer authorization is covered by the real
// server integration suite, not simulated by this server.
import { createServer } from "node:http";
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
const avatar = readFileSync(
  join(
    dirname(fileURLToPath(import.meta.url)),
    "../../../crates/server/assets/avatar-presets/familiars-patch.png",
  ),
);
const logo = "/v1/avatars/avatar_01933b5a000070008000000000000001/circle-64.png";
const host = "k3m9pq2r7x";
const channel = "appchan_01933b5a000070008000000000000001";
let mode = "multi_chat";
let viewPlacement = "none";
let appearance = { theme: "current", color_mode: "system" };
let published = true;
function config() {
  return {
    channel_id: channel,
    name: "Studio",
    description: "A thoughtful partner for research, writing, and getting work done.",
    interface_mode: mode,
    features: { threads: true, files: true },
    view_placement: viewPlacement,
    appearance,
    logo,
  };
}
createServer((request, response) => {
  const path = request.url?.split("?")[0] ?? "";
  if (path.startsWith("/publication/")) {
    published = path.endsWith("/published");
    response.end("ok");
    return;
  }
  if (path.startsWith("/appearance/")) {
    appearance = { theme: path.split("/")[2], color_mode: path.split("/")[3] };
    response.end("ok");
    return;
  }
  if (path.startsWith("/mode/")) {
    mode = path.split("/")[2];
    response.end("ok");
    return;
  }
  if (path.startsWith("/view/")) {
    viewPlacement = path.split("/")[2];
    response.end("ok");
    return;
  }
  if (
    ["/v1/application-hosts/studio", "/v1/application-hosts/library"].includes(path) &&
    published
  ) {
    response.setHeader("Content-Type", "application/json");
    response.end(
      JSON.stringify({
        application_id: `application_01933b5a00007000800000000000000${path.endsWith("library") ? "2" : "1"}`,
      }),
    );
    return;
  }
  if (
    /^\/v1\/applications\/application_01933b5a00007000800000000000000[12]\/config$/.test(path) &&
    published
  ) {
    response.setHeader("Content-Type", "application/json");
    response.end(
      JSON.stringify({
        name: path.includes("000002/config") ? "Library" : "Studio",
        description: "A shared workspace for the team.",
        appearance,
      }),
    );
    return;
  }
  if (path.startsWith("/v1/work-chat/hosts/")) {
    const label = path.split("/").pop();
    if (!/^[abcdefghijkmnpqrstuvwxyz23456789]{10}$/.test(label ?? "")) {
      response.statusCode = 404;
      response.end();
      return;
    }
    response.setHeader("Content-Type", "application/json");
    response.end(
      JSON.stringify({
        ...config(),
        channel_id: label === host ? channel : "appchan_01933b5a000070008000000000000002",
      }),
    );
    return;
  }
  if (path.endsWith("/chat/config")) {
    response.setHeader("Content-Type", "application/json");
    response.end(
      JSON.stringify({
        name: "Studio",
        description: "A thoughtful partner for research, writing, and getting work done.",
        interface_mode: mode,
        features: { threads: true, files: true },
        view_placement: viewPlacement,
        appearance,
        logo,
      }),
    );
    return;
  }
  if (request.url?.endsWith(logo)) {
    response.setHeader("Content-Type", "image/png");
    response.end(avatar);
    return;
  }
  response.statusCode = 404;
  response.end();
}).listen(9141, "127.0.0.1");
