// AI clients: My AI clients (Manage) and the organization's AI clients page.
export const messages: Readonly<Record<string, string>> = {
  "My AI clients": "我的 AI 客户端",
  "Apps like Claude, ChatGPT and Cursor that you approved to use Everruns MCP as you. Choose what each may do and in which organizations.":
    "你已批准以你的身份使用 Everruns MCP 的应用，例如 Claude、ChatGPT 和 Cursor。选择每个应用能做什么以及在哪些组织中使用。",
  "Changes apply within a minute. Narrowing never needs a new approval.":
    "更改会在一分钟内生效。缩小权限无需重新批准。",
  "All my organizations": "我的所有组织",
  "The client could not be updated:": "无法更新客户端：",
  "Read and change data, run agents, send messages.": "读取和更改数据、运行代理、发送消息。",
  "Read agents, sessions, files and history.": "读取代理、会话、文件和历史记录。",
  "{count} organizations": "{count} 个组织",
  "Blocked in {org}": "已在 {org} 中被阻止",
  "External AI clients (Claude, ChatGPT, Cursor, ...) that members of {org} approved to act as them here, and which clients this organization accepts.":
    "{org} 的成员已批准在此以其身份行事的外部 AI 客户端（Claude、ChatGPT、Cursor 等），以及本组织接受哪些客户端。",
  "Which clients may act in this organization": "哪些客户端可以在本组织中行事",
  "Applies to every member. A client that is not allowed stops working here within a minute; it keeps working in the member's other organizations.":
    "适用于所有成员。不被允许的客户端会在一分钟内在此停止工作；在该成员的其他组织中仍可使用。",
  "The policy could not be saved:": "无法保存策略：",
  "No AI clients act in this organization": "本组织中没有 AI 客户端在行事",
  "When a member approves an AI client to use Everruns MCP here, it appears in this list.":
    "当成员在此批准 AI 客户端使用 Everruns MCP 后，它会出现在此列表中。",
  "Status here": "此处状态",
  "Self-registered, redirects to": "自行注册，重定向到",
  Nobody: "无人",
  Unblock: "取消阻止",
  Block: "阻止",
  "Changes are recorded in the audit log. Members can still revoke their own clients in Settings > My AI clients.":
    "更改会记录在审计日志中。成员仍可在“设置 > 我的 AI 客户端”中撤销自己的客户端。",
  "Verified by {host}.": "已由 {host} 验证。",
  "Self-registered.": "自行注册。",
  "Redirects to {hosts}.": "重定向到 {hosts}。",
  "Organization rule": "组织规则",
  "People using it here": "在此使用它的人",
  "Remove cuts that person's client off in this organization only. It does not touch their other organizations.":
    "移除只会在本组织中切断此人的客户端，不影响其其他组织。",
  "The change could not be saved:": "无法保存更改：",
  "Any client": "任何客户端",
  "Members decide. Blocked clients below are still refused.":
    "由成员决定。下方被阻止的客户端仍会被拒绝。",
  "Verified clients only": "仅限已验证的客户端",
  "Only clients identified by a metadata document (Claude, ChatGPT, Cursor). Self-registered ones are refused.":
    "仅限通过元数据文档识别的客户端（Claude、ChatGPT、Cursor）。自行注册的客户端会被拒绝。",
  "Approved clients only": "仅限已批准的客户端",
  "Only clients an admin marked Allowed below.": "仅限管理员在下方标记为允许的客户端。",
  "Members may use it here, whatever the policy.": "无论策略如何，成员都可以在此使用它。",
  "Follow the policy": "遵循策略",
  "Refused for every member here.": "在此对所有成员拒绝。",
  "Allowed by policy": "策略允许",
  "Refused: not verified": "已拒绝：未验证",
  "Refused: not approved": "已拒绝：未批准",
  "Only organization admins can manage AI clients.": "只有组织管理员可以管理 AI 客户端。",
  "See the AI apps members use here and choose which ones may act":
    "查看成员在此使用的 AI 应用，并选择允许哪些应用行事",
  "Enterprise sign-in": "企业登录",
  "Let members connect AI clients through your company identity provider (Okta, Entra ID, ...), without a consent screen. The provider issues an identity assertion (ID-JAG) and the client exchanges it here for access to this organization only. The client policy above still applies.":
    "让成员通过公司的身份提供商（Okta、Entra ID 等）连接 AI 客户端，无需同意页面。提供商签发身份断言（ID-JAG），客户端在此将其兑换为仅限本组织的访问权限。上方的客户端策略仍然适用。",
  "Add identity provider": "添加身份提供商",
  "Identity providers could not be loaded:": "无法加载身份提供商：",
  "Identity provider": "身份提供商",
  Tenant: "租户",
  "Most access it can give": "可授予的最高访问权限",
  "People linked": "已关联人数",
  "No identity provider is trusted.": "尚未信任任何身份提供商。",
  "A person is matched by the provider's subject id once linked, otherwise by email among this organization's members. Nobody new joins the organization this way. Removing a provider ends its connections.":
    "关联后按提供商的主体 ID 匹配成员，否则按邮箱在本组织成员中匹配。不会有人借此新加入组织。移除提供商会终止其所有连接。",
  "The provider could not be removed:": "无法移除提供商：",
  "Members signed in to this provider can connect AI clients to {org}.":
    "登录此提供商的成员可以将 AI 客户端连接到 {org}。",
  "Issuer URL": "签发方 URL",
  "Tenant (optional)": "租户（可选）",
  "Only when the provider sends a tenant claim": "仅当提供商发送 tenant 声明时填写",
  "Keys URL (optional)": "密钥 URL（可选）",
  "Found from the issuer's OpenID configuration when empty": "留空时从签发方的 OpenID 配置中获取",
  "A client can still ask for less with scope mcp:read.":
    "客户端仍可通过 scope mcp:read 请求更少权限。",
  "Read-only tools and commands, whatever the client asks for.":
    "只读工具和命令，无论客户端请求什么。",
  "The provider could not be added:": "无法添加提供商：",
  "via {provider}": "通过 {provider}",
  "Managed by {provider}": "由 {provider} 管理",
  "Your organization's identity provider manages this connection. It comes back when the provider signs you in again; to stop it for good, ask an admin of that organization.":
    "此连接由你所在组织的身份提供商管理。提供商再次为你登录时它会恢复；如需彻底停止，请联系该组织的管理员。",
};
