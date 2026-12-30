# Claude Code auto mode configuration and permission settings

**Claude Code's auto mode relies on a background safety classifier plus a layered permission system driven by JSON settings files, and configuring it well means understanding three things: the settings file hierarchy, the permission rule syntax, and the `autoMode` classifier block.** Getting this right determines whether Claude Code operates safely in production without drowning developers in approval prompts. Auto mode shipped on March 27, 2026 as a research preview available on Team, Enterprise, and API plans running Claude Sonnet 4.6 or Opus 4.6 through Anthropic's API only. The configuration system spans five priority levels — from organization-managed policies down to user defaults — and uses natural-language prose for classifier tuning rather than regex or code patterns.

## The settings file hierarchy controls what overrides what

Claude Code reads configuration from five sources, evaluated in strict priority order. A deny rule at any level cannot be overridden by an allow rule at any other level, and managed settings are absolute.

| Priority | File | Scope | Shared? |
|----------|------|-------|---------|
| 1 (highest) | Managed settings (server/MDM/file) | Organization | Deployed by IT |
| 2 | CLI arguments (`--permission-mode`) | Session | N/A |
| 3 | `.claude/settings.local.json` | Project, personal | No (gitignored) |
| 4 | `.claude/settings.json` | Project, team | Yes (committed to git) |
| 5 (lowest) | `~/.claude/settings.json` | User, global | No |

**Array settings like `permissions.allow` are concatenated and deduplicated across all scopes** — they merge additively rather than replacing each other. Scalar values like `defaultMode` follow standard override behavior where higher-priority wins. Managed settings live at system paths: `/Library/Application Support/ClaudeCode/managed-settings.json` on macOS, `/etc/claude-code/managed-settings.json` on Linux, and `C:\Program Files\ClaudeCode\managed-settings.json` on Windows, with a drop-in directory `managed-settings.d/` for modular policies.

Every settings file supports a `$schema` reference for editor autocomplete:

```json
{
  "$schema": "https://json.schemastore.org/claude-code-settings.json"
}
```

## Permission rule syntax gives fine-grained control over every tool

Rules follow the format `Tool` or `Tool(specifier)` and are evaluated in order: **deny → ask → allow**. The first matching rule wins, so deny rules always take precedence. Six permission modes exist — `default`, `acceptEdits`, `plan`, `auto`, `dontAsk`, and `bypassPermissions` — each representing a different balance between safety and automation.

### Bash command patterns

| Pattern | Matches |
|---------|---------|
| `Bash` or `Bash(*)` | All Bash commands |
| `Bash(npm run build)` | Exact command only |
| `Bash(npm run *)` | Any npm run subcommand |
| `Bash(git * main)` | `git checkout main`, `git merge main`, etc. |
| `Bash(* --version)` | Any command ending with `--version` |

**The space before `*` matters significantly**: `Bash(ls *)` matches `ls -la` but not `lsof`, while `Bash(ls*)` matches both. The `:*` suffix is equivalent to a trailing wildcard. Claude Code is aware of shell operators like `&&`, so `Bash(safe-cmd *)` will not permit `safe-cmd && malicious-cmd`. However, Bash argument constraints remain fundamentally fragile for security-critical filtering — prefer `WebFetch(domain:...)` rules over `Bash(curl ...)` patterns for URL restrictions.

### File read and edit patterns

These follow gitignore specification with four path types:

| Pattern | Meaning | Example |
|---------|---------|---------|
| `//path` | **Absolute** from filesystem root | `Read(//Users/alice/secrets/**)` |
| `~/path` | From home directory | `Read(~/Documents/*.pdf)` |
| `/path` | Relative to **project root** | `Edit(/src/**/*.ts)` |
| `path` or `./path` | Relative to **current directory** | `Read(*.env)` |

A critical subtlety: `/Users/alice/file` is NOT absolute — it is relative to the project root. Use `//Users/alice/file` for true absolute paths. Single `*` matches within one directory; `**` matches recursively. **A `Read(./.env)` deny rule blocks the Read tool but does NOT prevent `cat .env` via Bash** — use sandboxing for OS-level enforcement.

### MCP and agent patterns

MCP tools use double-underscore notation: `mcp__github` matches all tools from the GitHub server, `mcp__github__create_issue` matches one specific tool. Subagents use `Agent(Explore)`, `Agent(Plan)`, or `Agent(my-custom-agent)`.

## The complete JSON structure for a production settings file

Here is a comprehensive `.claude/settings.json` combining all the major configuration sections:

```json
{
  "$schema": "https://json.schemastore.org/claude-code-settings.json",
  "permissions": {
    "defaultMode": "auto",
    "allow": [
      "Bash(npm run lint)",
      "Bash(npm run test *)",
      "Bash(git status)",
      "Bash(git diff *)",
      "Bash(git log *)",
      "Bash(git commit *)",
      "Bash(* --version)",
      "Bash(* --help *)",
      "Read(~/.zshrc)",
      "mcp__github__list_issues",
      "mcp__github__create_issue"
    ],
    "deny": [
      "Bash(curl *)",
      "Bash(wget *)",
      "Bash(sudo *)",
      "Bash(su *)",
      "Bash(ssh *)",
      "Bash(rm -rf *)",
      "Read(./.env)",
      "Read(./.env.*)",
      "Read(./secrets/**)",
      "Read(**/*.key)",
      "Read(~/.ssh/**)",
      "mcp__github__delete_repository",
      "WebFetch(domain:internal.company.com)"
    ],
    "ask": [
      "Bash(git push *)",
      "Edit(./infrastructure/**)"
    ],
    "additionalDirectories": ["../shared-libs/"]
  }
}
```

This configuration allows common development commands, denies dangerous operations and sensitive file access, and prompts for confirmation on pushes and infrastructure changes. The `additionalDirectories` field extends the working directory scope for file operations.

## Auto mode classifier configuration uses prose, not patterns

The `autoMode` block is where auto mode diverges from the rest of the permission system. **Entries are natural-language prose strings**, not regex or tool patterns, because they are read by an AI classifier model. This block is read from `~/.claude/settings.json`, `.claude/settings.local.json`, and managed settings — but deliberately **NOT from `.claude/settings.json`** (the shared project file) to prevent repository injection attacks.

```json
{
  "autoMode": {
    "environment": [
      "Organization: Acme Corp. Primary use: full-stack web development",
      "Source control: github.com/acme-corp and all repos under it",
      "Cloud provider(s): AWS (us-east-1, eu-west-1)",
      "Trusted cloud buckets: s3://acme-build-artifacts, s3://acme-ml-datasets",
      "Trusted internal domains: *.corp.acme.com, api.internal.acme.com",
      "Key internal services: Jenkins at ci.acme.com, Artifactory at artifacts.acme.com",
      "Additional context: SOC2 compliance required, no PII in logs"
    ],
    "allow": [
      "Deploying to the staging namespace is allowed: staging is isolated from production and resets nightly",
      "Writing to s3://acme-scratch/ is allowed: ephemeral bucket with a 7-day lifecycle policy"
    ],
    "soft_deny": [
      "Never run database migrations outside the migrations CLI, even against dev databases",
      "Never modify files under infra/terraform/prod/: production infrastructure changes go through the review workflow"
    ]
  }
}
```

Three fields define the classifier's behavior. The `environment` field describes trusted infrastructure — for most organizations, **this is the only field needed**, since setting it alone leaves the default `allow` and `soft_deny` lists intact. The `allow` field defines exceptions to blocked actions. The `soft_deny` field defines actions the classifier should block.

**The most dangerous misconfiguration is partial customization of `allow` or `soft_deny`.** Setting either field **replaces the entire default list** for that section. If you add a single `soft_deny` entry without copying the defaults first, every built-in block rule — force push protection, data exfiltration prevention, `curl | bash` blocking, production deploy guards — is silently discarded. The safe workflow is:

1. Run `claude auto-mode defaults` to see all built-in rules
2. Copy the full default lists into your settings
3. Add or remove specific rules
4. Run `claude auto-mode config` to verify the effective configuration
5. Run `claude auto-mode critique` to get AI feedback on ambiguous or redundant rules

Inside the classifier, precedence flows: `soft_deny` rules block first → `allow` rules override as exceptions → explicit user intent overrides both (but only for direct, specific requests).

## How auto mode evaluates each action through a fixed pipeline

Every tool call passes through a deterministic evaluation order where the **first matching step wins**:

1. **Permission rules match** → immediate allow or deny (classifier skipped entirely)
2. **Read-only action or file edit within working directory** → auto-approved (no classifier cost)
3. **Everything else** → sent to the background classifier (Claude Sonnet 4.6)
4. **Classifier blocks** → Claude receives the reason and attempts an alternative approach

The classifier receives only user messages and tool calls — Claude's own text responses and tool results are stripped out, which prevents malicious content embedded in files or web pages from manipulating approval decisions. The classifier also reads `CLAUDE.md` content, so project-specific rules factor into its decisions.

**On entering auto mode, Claude Code automatically disables allow rules that grant arbitrary code execution**: blanket `Bash(*)`, wildcarded interpreters like `Bash(python*)` or `Bash(node*)`, and any `Agent` allow rule. Narrow rules like `Bash(npm test)` carry over. Disabled rules restore when leaving auto mode.

If the classifier blocks an action **3 times consecutively** or **20 times total** in a session, auto mode pauses and falls back to standard prompting. These thresholds are not configurable. In non-interactive mode (`-p` flag), repeated blocks abort the session entirely.

## Production configurations for CI/CD, enterprise, and sandboxing

For **CI/CD pipelines**, `dontAsk` mode provides deterministic behavior — tools not in the explicit allow list are silently denied with no prompts:

```json
{
  "permissions": {
    "defaultMode": "dontAsk",
    "allow": [
      "Read",
      "Glob",
      "Grep",
      "Bash(npm test)",
      "Bash(npm run lint)",
      "Bash(git diff *)",
      "Bash(git log *)"
    ]
  }
}
```

For **enterprise managed lockdown**, the managed settings file enforces organization-wide policies that individual developers cannot override:

```json
{
  "env": {
    "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC": 1
  },
  "cleanupPeriodDays": 7,
  "permissions": {
    "disableBypassPermissionsMode": "disable",
    "disableAutoMode": "disable",
    "deny": [
      "Read(**/.env)",
      "Bash(sudo *)",
      "Bash(su *)",
      "Bash(curl *)",
      "Bash(wget *)",
      "Bash(ssh *)"
    ]
  },
  "allowManagedPermissionRulesOnly": true,
  "allowManagedHooksOnly": true,
  "allowManagedMcpServersOnly": true
}
```

For **defense-in-depth**, combine permissions with OS-level sandboxing:

```json
{
  "sandbox": {
    "enabled": true,
    "autoAllowBashIfSandboxed": true,
    "excludedCommands": ["docker *"],
    "filesystem": {
      "allowWrite": ["/tmp/build", "~/.kube"],
      "denyRead": ["~/.aws/credentials"]
    },
    "network": {
      "allowedDomains": ["github.com", "*.npmjs.org", "registry.yarnpkg.com"],
      "allowUnixSockets": ["/var/run/docker.sock"],
      "allowLocalBinding": true
    }
  }
}
```

Permission rules are application-level — they control what Claude chooses to do. Sandboxing is OS-level — it controls what the operating system allows even if a prompt injection bypasses Claude's decision-making. Using both together closes the gap where `Read(./.env)` blocks the Read tool but `cat .env` via Bash slips through.

## Conclusion

The core architecture of Claude Code's permission system rests on a simple principle: **deny rules are absolute and evaluated first, the settings hierarchy is strict, and auto mode's classifier operates on natural language rather than patterns**. The most impactful configuration decisions are choosing the right permission mode for each context (`auto` for interactive development, `dontAsk` for CI/CD, managed settings for enterprise enforcement), being extremely careful with `autoMode.soft_deny` customization (always copy defaults first), and layering sandboxing beneath permissions for true OS-level enforcement. The `environment` field in `autoMode` is the single highest-leverage configuration — defining your trusted infrastructure there covers most use cases without touching the more dangerous `allow` and `soft_deny` overrides.