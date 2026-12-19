# Where a conversation lives

The [product record](pdr/rustoco.md) describes the user experience. The first decision in [main.rs](../src/main.rs) is whether to open live sessions or play recordings. Only a build with the `simulation` feature can enter playback.

## Live sessions

[The desktop app](../src/live/mod.rs) groups sessions under registered projects (`Project -> Session`), tracks which session is visible and polls every connected session. The project-grouped sidebar, permission controls, dialogs and composer live in [view.rs](../src/live/view.rs). Each [conversation view](../src/live/transcript.rs) keeps its own draft, disclosure expansion map, cached tool detail logs, unread background completion state and scroll position. Switching sessions leaves the other processes running.

[Session](../src/session.rs) owns one process connection, its pending permission requests and a durable transcript. New sessions opened from a project start in `Phase::Draft` without spawning an executable; users can switch agents before the first turn, and submitting the first prompt persists the file, auto-titles the session (unless manually renamed) and connects the agent. A background session keeps its own event queue when the user switches views. [The ACP client](../src/acp.rs) handles line-delimited JSON-RPC over the agent’s standard streams. [Protocol state](../src/acp/session.rs) matches replies to requests during initialization, session creation or restoration, prompting and cancellation, and decodes streaming text, reasoning, `plan` replacements, and rich `tool_call` / `tool_call_update` payloads (`kind`, `locations`, text/diff/terminal content, raw input/output, and exit codes) while tolerating unknown fields.

Streaming updates coalesce into durable `Message` records in `Session`: consecutive assistant or thought chunks append in place, `plan` updates replace the current turn's `Message::Plan` snapshot in place (or clear it on an empty list), partial `tool_call_update` patches merge without clearing omitted fields, and turn completion records a `Message::TurnEnd` with the stop reason and elapsed duration. [Conversation projection](../src/live/transcript.rs) maps those records into flat Runestone `Transcript` rows with stable IDs using shared activity icons from [icons.rs](../src/icons.rs): reasoning renders as collapsible disclosures, plans render as standalone `Tasks` disclosures backed by `Body::Tasks`, consecutive work items group behind live or closed summaries while keeping failed tools and final answers visible, and expanded tools render locations, input/output, and unified diffs in cached `Log` panes.

A process per session costs more memory than multiplexing several sessions onto one process. It lets us stop or reconnect one agent without interrupting another, including agents that only handle one active prompt.

[Storage](../src/storage.rs) keeps registered projects in `projects.json` (id, display name, canonical directory path, collapsed/expanded state and optional default agent) and saves each session history separately under `sessions/`. Sessions belong to the project whose canonical path matches their `cwd`. On first launch without `projects.json`, existing saved sessions auto-register their directories as projects. If `projects.json` already exists and a saved session does not match any registered project, it stays accessible under an "Other sessions" group rather than disappearing. Removing a project stops its live processes and updates `projects.json` without touching user files on disk.

Opening local history does not run an executable. Resuming requires an agent that can restore the remote session ID. A failed resume leaves the local history readable. Permission requests never survive the process that asked for them. Deleting a session reaps any running subprocess before removing its file so shutdown cannot rewrite it.

## Recorded sessions

[The simulation UI](../src/simulation/mod.rs) starts [rustoco-simulator](../src/bin/rustoco-simulator.rs) beside the application executable. The child owns the read-only SQLite connection and playback clock. The parent sends controls and receives snapshots and requested tool details as JSON lines. Closing the pipe ends the session.

The recording protocol supports stepping through prepared data and advancing many recorded threads. It cannot verify ACP interoperability. Exercise live protocol behavior with the [stdio tests](../src/acp/tests.rs).
