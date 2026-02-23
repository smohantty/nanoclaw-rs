# How the Agent Selects and Executes Skills

This document describes the full NanoClaw system — how an agent receives a user request, determines which skill to run, and executes it. The skill engine (this Rust POC) handles the execution phase; the agent layer and orchestrator are future components.

## System Overview

```
┌──────────────────────────────────────────────────────────┐
│  User sends message via WhatsApp/Telegram/CLI            │
└────────────────────────┬─────────────────────────────────┘
                         ▼
┌──────────────────────────────────────────────────────────┐
│  Orchestrator                                             │
│  - Receives message from channel                          │
│  - Loads group context (CLAUDE.md, session, history)      │
│  - Routes to Claude Agent SDK                             │
└────────────────────────┬─────────────────────────────────┘
                         ▼
┌──────────────────────────────────────────────────────────┐
│  Agent (Claude Agent SDK)                                 │
│  - Understands user intent                                │
│  - Reads available skills from .claude/skills/            │
│  - Decides: answer directly, use tools, or apply a skill  │
│  - If skill needed: invokes skill engine CLI              │
└────────────────────────┬─────────────────────────────────┘
                         ▼
┌──────────────────────────────────────────────────────────┐
│  Skill Engine (this Rust POC)                             │
│  - Validates manifest                                     │
│  - Acquires lock, creates backup                          │
│  - Three-way merges, structured ops                       │
│  - Runs tests, updates state                              │
│  - Returns result (success/failure/conflicts)             │
└──────────────────────────────────────────────────────────┘
```

## Phase 1: Message Reception

The orchestrator (a single Node.js or Rust process) connects to a messaging channel and polls for new messages.

```
User: "@Andy add Telegram support"
```

The orchestrator:
1. Checks if the message matches the trigger pattern (`@Andy`)
2. Catches up on recent conversation context
3. Loads the group's `CLAUDE.md` for persistent memory
4. Loads the session for conversation continuity
5. Sends the full context to Claude Agent SDK

## Phase 2: Agent Intent Understanding

Claude (running inside an isolated container) receives the message and its context. It has access to:

### Available Information

| Source | What It Contains |
|--------|-----------------|
| `CLAUDE.md` (global) | User preferences, facts, shared context |
| `CLAUDE.md` (group) | Group-specific memory, past interactions |
| Session transcript | Recent conversation history |
| `.claude/skills/` directory | All available skill packages |
| `state.yaml` | Currently applied skills |

### How the Agent Discovers Skills

The agent reads the `.claude/skills/` directory to find available skills. Each skill has a `SKILL.md` that describes what it does in natural language and a `manifest.yaml` with structured metadata:

```
.claude/skills/
├── add-telegram/
│   ├── SKILL.md          "Adds Telegram as a messaging channel..."
│   ├── manifest.yaml     skill: add-telegram, depends: [], conflicts: [add-discord]
│   ├── add/              New files
│   └── modify/           Modified files
├── add-gmail/
│   ├── SKILL.md          "Adds Gmail integration for reading/sending email..."
│   └── ...
└── add-logging/
    ├── SKILL.md          "Adds structured logging to the project..."
    └── ...
```

### Decision Process

The agent follows this logic:

```
1. Parse user intent
   "add Telegram support" → user wants the Telegram channel skill

2. Search available skills
   Scan .claude/skills/ directories
   Read SKILL.md files to match intent
   → Found: add-telegram

3. Check applicability
   Read manifest.yaml:
   - Does it conflict with applied skills? (check state.yaml)
   - Are its dependencies met?
   - Is the core version compatible?

4. Decide action
   a) If exact skill match → propose and apply
   b) If partial match → ask user to clarify
   c) If no match → explain what's available, or offer to build it
   d) If simple question → answer directly without any skill
```

### Example: Matching Intent to Skill

```
User: "add Telegram support"
Agent thinks:
  - Intent: add a messaging channel (Telegram)
  - Scans .claude/skills/:
    - add-telegram/SKILL.md: "Adds Telegram as a messaging channel..."  ← MATCH
    - add-gmail/SKILL.md: "Adds Gmail integration..."  ← not relevant
    - add-logging/SKILL.md: "Adds structured logging..."  ← not relevant
  - Reads add-telegram/manifest.yaml:
    - depends: [] → no dependencies needed
    - conflicts: [] → no conflicts with applied skills
  - Decision: apply add-telegram
```

### Example: Ambiguous Request

```
User: "make it faster"
Agent thinks:
  - Intent: performance improvement — too vague for a specific skill
  - No single skill matches "make it faster"
  - Decision: ask clarifying questions
    "What's slow? Startup time, message processing, or API responses?"
```

### Example: No Skill Needed

```
User: "what skills are installed?"
Agent thinks:
  - Intent: status query, not a modification
  - Decision: read state.yaml and report
    "You have 2 skills applied: add-telegram v1.0.0 and add-logging v1.0.0"
```

## Phase 3: Skill Execution

Once the agent decides to apply a skill, it invokes the skill engine:

```bash
nanoclaw-skills apply .claude/skills/add-telegram
```

The skill engine takes over and runs the full apply flow (see [apply-flow.md](apply-flow.md) for the detailed 12-step walkthrough).

### Success Path

```
Agent: "I'll add Telegram support to your project."
Agent: $ nanoclaw-skills apply .claude/skills/add-telegram
Engine: Successfully applied skill: add-telegram v1.0.0
Agent: "Done! Telegram support has been added. Here's what changed:
        - Added src/channels/telegram.ts (Telegram connector)
        - Modified src/index.ts (registered Telegram channel)
        - Added TELEGRAM_BOT_TOKEN to .env.example
        You'll need to set your Telegram bot token in .env to activate it."
```

### Conflict Path

```
Agent: $ nanoclaw-skills apply .claude/skills/add-metrics
Engine: Failed — Merge conflicts in: src/main.rs
Agent reads the conflict markers in src/main.rs
Agent reads the skill's SKILL.md and any .intent.md files
Agent resolves the conflict using its understanding of both changes
Agent: "There was a merge conflict in src/main.rs where the logging and
        metrics skills both modify the initialization section. I've resolved
        it to include both. Here's what the merged code looks like: ..."
```

### Failure Path

```
Agent: $ nanoclaw-skills apply .claude/skills/add-discord
Engine: Failed — Conflicting skills: add-telegram
Agent: "I can't add Discord because it conflicts with Telegram, which is
        already installed. Would you like me to:
        1. Uninstall Telegram first, then add Discord
        2. Keep Telegram and skip Discord"
```

## Phase 4: Post-Apply

After successful skill application, the agent:

1. **Reports the changes** — lists added/modified files, new env vars, new dependencies
2. **Guides next steps** — "Set your API key in .env", "Run the container build", etc.
3. **Updates memory** — records in CLAUDE.md that the skill was applied
4. **Runs any manual steps** — some skills need follow-up actions the agent can perform

## The Agent's Role vs. The Engine's Role

| Concern | Agent (Claude) | Engine (Rust binary) |
|---------|---------------|---------------------|
| Understanding user intent | Yes | No |
| Selecting which skill to apply | Yes | No |
| Validating manifest | No | Yes |
| Three-way merging files | No | Yes |
| Resolving merge conflicts | Yes (reads intent, generates fix) | Detects and reports |
| Running structured operations | No | Yes |
| Explaining changes to user | Yes | No |
| Acquiring/releasing locks | No | Yes (RAII) |
| Backup/restore safety | No | Yes (RAII) |
| State management | No | Yes |
| Running tests | No | Yes (shells out) |
| Guiding next steps | Yes | No |

The split is deliberate: the engine handles everything that must be **deterministic and safe** (merging, locking, backup, state). The agent handles everything that requires **understanding and judgment** (intent, conflict resolution, user communication).

## Skill Discovery Patterns

### Slash Commands

Users can invoke skills directly by name:

```
User: "/add-telegram"
```

This bypasses the intent-matching phase — the agent knows exactly which skill to run.

### Natural Language

```
User: "I want to receive messages on Telegram"
```

The agent maps this to the `add-telegram` skill by reading SKILL.md descriptions.

### Guided Selection

```
User: "what can I add to this project?"
Agent: reads .claude/skills/ and state.yaml
Agent: "Here are the available skills:
        - add-telegram: Add Telegram as a messaging channel
        - add-gmail: Add Gmail integration
        - add-logging: Add structured logging
        Already installed: (none)
        Which would you like to add?"
```

### Composition

```
User: "set up a full monitoring stack"
Agent: maps to multiple skills
Agent: "I'll apply these skills in order:
        1. add-logging (no dependencies)
        2. add-metrics (no dependencies)
        Shall I proceed?"
```

The agent applies skills sequentially, checking that each succeeds before proceeding to the next.

## Future: Rust Agent Layer

The current POC is the skill engine only. The future Rust implementation will add:

1. **CLI stdin/stdout channel** — read user input from stdin, write responses to stdout
2. **Direct Anthropic API calls** — invoke Claude directly, no Agent SDK dependency
3. **Orchestrator** — message loop, session management, skill discovery
4. **Tool dispatch** — route tool calls to the skill engine, file system, web, etc.

The skill engine's API (`apply_skill()`, `replay_skills()`, `uninstall_skill()`, etc.) is already designed to be called programmatically from a Rust orchestrator.
