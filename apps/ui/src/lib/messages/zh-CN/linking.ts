// Self-service account linking (Settings › Profile › Linked accounts).
export const messages: Readonly<Record<string, string>> = {
  "Linked accounts": "已关联账户",
  "When you talk to an agent from Slack or GitHub, a linked account is you: same roles, same approvals, same sessions.":
    "当你在 Slack 或 GitHub 中与智能体对话时，已关联账户就是你：相同的角色、相同的审批、相同的会话。",
  "Loading linked accounts…": "正在加载已关联账户…",
  "Linked accounts could not be loaded.": "无法加载已关联账户。",
  Primary: "主账户",
  "Unlink this account? It starts over as a separate person; what it brought stays with you.":
    "取消关联此账户？它将作为独立的人重新开始；它带来的内容仍归你所有。",
  "Link a Slack account": "关联 Slack 账户",
  "Sign in to GitHub to link": "登录 GitHub 以关联",
  "Send this to any agent in Slack as a direct message. It proves the Slack account is yours. The code expires in 15 minutes.":
    "在 Slack 中以私信形式将此内容发送给任意智能体。这可证明该 Slack 账户属于你。代码将在 15 分钟后过期。",
  "Waiting for your message…": "正在等待你的消息…",
  "Linking moves that account's sessions, connections and roles to you. Unlinking keeps them with you and starts the account fresh as a separate person.":
    "关联会把该账户的会话、连接和角色转移给你。取消关联后这些仍归你所有，该账户将作为独立的人重新开始。",
  "Everruns console": "Everruns 控制台",
  "Link account": "关联账户",
  "This link could not be found.": "找不到此关联。",
  "Link {provider} account {account}?": "关联 {provider} 账户 {account}？",
  "Link a {provider} account": "关联一个 {provider} 账户",
  "Waiting for {provider} to confirm the account is yours…":
    "正在等待 {provider} 确认该账户属于你…",
  "This account is linked.": "此账户已关联。",
  "This attempt was replaced or cancelled. Start linking again.":
    "此次尝试已被替换或取消。请重新开始关联。",
  "{provider} confirmed you own this account. Agents in this organization already know it as {name}.":
    "{provider} 已确认此账户属于你。此组织中的智能体已将其识别为 {name}。",
  "What moves to you": "将转移给你的内容",
  "{count} sessions it took part in": "它参与过的 {count} 个会话",
  "{count} connections": "{count} 个连接",
  "Roles: {roles}": "角色：{roles}",
  "No roles": "无角色",
  "Its own identity is archived, not deleted. Its history stays and points to you. You keep every role either of you held.":
    "它自己的身份将被归档，而不是删除。其历史记录保留并指向你。你将保留你们任一方持有的所有角色。",
  "{provider} confirmed you own this account. Agents have not met it yet; from now on they will know it as you.":
    "{provider} 已确认此账户属于你。智能体尚未见过它；从现在起它们会将其识别为你。",
  "Back to your profile": "返回你的个人资料",
  "Linked by sign-in": "通过登录关联",
  "Unlink this account? It starts over as a separate actor; what it brought stays with this person.":
    "取消关联此账户？它将作为独立的参与者重新开始；它带来的内容仍归此人所有。",
  "Revoke this identity? Its current runtime credentials will be revoked and it cannot be used again.":
    "撤销此身份？其当前的运行时凭据将被撤销，且无法再次使用。",
  "Only the person can link an account, by signing in to it. Accounts are never matched by email.":
    "只有本人可以通过登录来关联账户。账户从不按电子邮件匹配。",
  "Something went wrong.": "出了点问题。",
};
