# The AI panel

**Rail → AI** opens a panel in the left sidebar. Describe a screen, page or component and press **Design** (or <kbd>Ctrl</kbd>+<kbd>Enter</kbd>): a coding agent you already have installed builds it in the open file as ordinary, editable layers. Every change lands on the canvas as it is made and goes through the editor's undo stack, so <kbd>Ctrl</kbd>+<kbd>Z</kbd> takes it back like any other edit.

## Agents

| Agent | Install | Sign in once |
|---|---|---|
| Claude Code | `npm i -g @anthropic-ai/claude-code` | run `claude` in a terminal and log in |
| Codex | `npm i -g @openai/codex` | `codex login` |
| Gemini CLI | `npm i -g @google/gemini-cli` | run `gemini` in a terminal and log in |

Pick the agent and its model in the two menus under the brief. An agent that is not installed is marked "(not installed)" in the menu, and the panel says how to install it instead of offering **Design**.

desigma looks for the agent on `PATH`, also in the saved user and system `PATH` (an app started from the Start Menu can receive a shortened one) and in npm's global folder. If Claude Code is installed somewhere else, set `DESIGMA_CLAUDE` to the full path of the `claude` executable.

## What happens on Design

- desigma turns on the agent bridge for the open document (Preferences → *Allow MCP agents to control this editor*) and keeps it on.
- It starts the agent headless with an MCP configuration for that run only, pointing at `desigma-mcp` beside the desigma executable. Nothing is written to the agent's own settings: Gemini CLI's configuration goes into a scratch folder's `.gemini/settings.json`, never yours.
- The agent's tools are limited to desigma's MCP tools plus reading files:
  - Claude Code runs with `--strict-mcp-config --tools Read --allowedTools mcp__desigma Read`.
  - Codex runs in its read-only sandbox, with only desigma's tools pre-approved for the run.
  - Gemini CLI runs with its shell, web, file-writing and memory tools excluded.
- What the agent does streams into the panel as steps (Create, Lay out, Draw, Set type…) with its final reply. **Stop** ends the agent and everything it started.
- A follow-up in the same conversation resumes the agent's session (Claude Code and Codex), so "make the header darker" edits the same design, also after desigma restarts.

desigma never handles an API key: each agent runs on its own login.

## Chats

Conversations are kept per design file, in the library's `ai-chats/` folder, several per file. The title at the top of the panel lists this file's chats: start a new one with **+**, and rename, pin or delete the open one with **⋯**. A chat is named after its first brief. A run that was cut short by closing desigma reopens marked Stopped. A document that was never saved keeps its chat in memory only.
