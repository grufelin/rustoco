# Rustoco

Rustoco aims to be a full-featured desktop orchestrator for coding agents that support the Agent Client Protocol (ACP).

## Working with agents

A developer should be able to start a session, send work to an agent, follow its progress, respond to requests for permission and interrupt work. When several agents are running, switching conversations should leave the others running. Keep session status visible in a persistent sidebar so a request from a background agent is easy to spot. Show which agent will receive a response before the user sends it.

Long tool output can make it hard to find the answer. Keep conversation text readable, group related work and let people inspect tool details on demand. Preserve the reader's place as new output arrives and provide a quick way back to the latest update.

Use Adwaita styling while keeping settings accessible from the sidebar. Keep overlays visually distinct when reduced motion is enabled, even without animated transitions or shadows.

## Simulation

Recorded conversations let developers reproduce a particular interaction, step through updates and test many active sessions without running real agents. Patterns, Replay and Stress serve those jobs. Recorded commands and approval requests are passive. Replaying them must never execute work or grant permission.

The user supplies the dataset, which may be a fixture distributed with the project. Keep recordings and playback state separate from the user's real sessions so testing cannot change their history.
