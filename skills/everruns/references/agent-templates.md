# Create and adopt reusable agents

Use this guide when publishing an agent other organizations can adopt, or when
adopting a package with a `setup` contract. Discover the connected deployment's
commands first: older releases reject `setup` and do not offer setup commands.
Never claim that a normal import has configured connections or started work.

## Author the package

Start with an ordinary portable package (see [agents-as-files.md](agents-as-files.md)).
Keep a generic job description in `instructions.md`. Refer to the appended
**Adoption configuration** by input name instead of embedding an organization's
repositories, Slack IDs, personal commit identity, or connection IDs.

Declare `[requires]` for destination providers, connections by provider/name,
GitHub permission levels, credentialed channel names and secret names. Requirements
are dependency checks, not credential values. Prefer destination model defaults;
an explicit unavailable model or harness needs resolution before configuration
can finish. Coding is a built-in harness, but it needs an Agent sandbox policy naming a container or managed provider.

Add a versioned `[setup]` with:

- `inputs`: a JSON Schema object with `properties`, titles, descriptions,
  required fields and useful defaults. At most 32 inputs and 64 KiB of setup.
- `guidance`: short, plain-text installation instructions shown to the user.
- `bindings`: input names and explicit JSON pointers to authored name, display
  name, description, model, harness, team-member list, capability configuration
  or supported trigger settings. A destination must already exist, except the
  named `members` slot. For bundled
  workers, paths start with `/agents/<index>/`.
- `conversations`: an input containing a Slack channel ID, the package's named
  Slack channel, and schedule-trigger names to run in that conversation.

Do not put secrets in inputs or defaults. Use a schema fragment without `$schema`.
Do not use remote schema references,
regular expressions, schema dependencies, dynamic object maps, installation
scripts, or arbitrary form widgets. Expanded forms are limited to 256 fields. Setup
collects configuration; connections and credential entry use Everruns' existing
secure pages. There is no shell expansion or global placeholder replacement.
Runtime trigger expressions such as `{{github.repository}}` retain their meaning.

For a repository-list input, a binding to a repository capability's
`/config/repositories` can declare `repository_access = "read"` or `"write"`.
The compiler converts owner/repository strings to repository entries. Set that
capability's `add_repositories = "off"` to keep sandbox repository access within
the configured list. GitHub App installation access and normal tool policy
remain authoritative; a prompt is not an authorization boundary.

Bundle an implementation worker under `team/` when the template needs one.
Use `x-everruns-picker = "agents"` on a single-item string-array input bound
to `/members` to offer an existing worker. An empty selection keeps bundled
defaults; a nonempty selection replaces them without changing the selected
agents. `x-everruns-picker = "github.repositories"` on a repository-name array
uses repositories visible through the agent’s GitHub connection.

Use the generated team inventory when addressing it: adoption gives bundled
workers installation-specific names. Team memory is useful for coordinator
and worker decisions; choose a named memory only when sharing outside the team
is intentional. Linked `members` require existing destination agents.

The complete example lives at
[examples/agents/housekeeping-template](https://github.com/everruns/everruns/tree/main/examples/agents/housekeeping-template).
It has generic instructions, a Developer, a Slack channel, two schedules,
repository selection, owner, timezone and merge policy. The public schema and
source example own exact syntax; do not invent unsupported fields.

## Validate before publishing

1. Run `everruns agents validate <folder>` and review its diagnostics.
2. Check folder, ZIP and self-contained export round trips. Setup belongs to
   the portable definition; installed credentials and source-sync grants do not.
3. Adopt into a fresh test organization. Save incomplete answers, reload, and
   finish configuration. Confirm stale setup revisions are refused.
4. Connect the coordinator and each worker independently. Install Slack and
   invite the bot into its selected channel. Review the resulting schedules,
   model, capabilities and requested GitHub permissions.
5. Confirm no channel or schedule starts during setup. Select **Start agent**
   only within the user's authorization. Test a real run separately when
   authorized, then inspect the actual Slack delivery and worker result.
6. Put the complete package in GitHub, with the manifest at a stable folder.
   Document what it does, its access requirements and how to adopt that path.

## Help someone adopt

Use the person's own deployment and the existing import review. A template
imports as a paused setup shell. It retains the original package, answers and
revision, so the user can leave and return. File imports open guided setup.
For GitHub, preview the repository/branch/path and adopt the reviewed template
snapshot; this records provenance without turning on continuous sync.

Discover `get_agent_setup`, `save_agent_setup`, and `start_agent_setup` (CLI:
`agents setup get`, `save`, `start`) on the deployed server. Read the current
revision before saving. Supply answers as JSON; saving partial answers and
finishing configuration are distinct operations. Read back the stored result.
Never collect OAuth tokens or API keys in chat or setup answers.

Finishing creates ordinary configured agents, draft channels and disabled
schedules. It keeps the coordinator paused. Follow returned requirement checks
and existing connection/channel pages. Starting is a separate permission-checked
operation: it verifies requirements, publishes declared enabled channels, binds Slack
conversation schedules, and enables the declared triggers. Retrying a stale or
already-started revision is refused.

Bundled workers remain paused for external ingress; team delegation still works.
Only the lead's declared channels and triggers are activated by this operation.
Configure a worker's own ingress separately if the design requires it.

An incomplete installation exports its original template. A completed agent
exports its configured definition using the usual credential redaction.
Re-exporting a configured agent does not turn it into a reusable template:
author and validate the generic setup contract explicitly.

Keep adoption separate from deployment source sync. Pull sync owns authored
configuration; two-way sync publishes authored edits. Neither is a template
upgrade mechanism preserving local answers. Adopt a reviewed snapshot, or sync
a repository containing the person's configured deployment.
