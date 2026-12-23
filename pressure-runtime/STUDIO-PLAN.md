# Pressure Studio work plan

## 1. Transport and layout repair

The reported Agents view painted the transport labels and the output level in the same strip. Check the complete native app with the installed theme as well as the widget harness. Keep a single transport for Generation, Agents and Mastering. Use the existing session commands, native recording control and stereo meter. Every icon needs a tooltip and an accessible name. Play becomes Pause while running. Pause ends an active take at the current position. Stop follows the editor's return behavior.

- Verify the control rectangles and meter at 310, 777 and 1600 logical points. Test tab switching, scrolling and keyboard focus with long project and file names. At narrow widths move the meter below the buttons. Do not let the meter consume an entire wrapping row.
- At 740 and 1110 available points switch from one pane to two and three respectively. Keep navigation reachable and the active project visible where space allows. Validate on Windows at 90%, 100%, 125% and 150% before declaring all scaling cases covered.
- Keep full labels for generation, paid actions, permission choices and destructive changes. Use icons for search, refresh, local file linking and adding prepared audio. A single add must create one new lane per selected file at beat zero with warp off. Check undo and the target tab.

## 2. Connection continuity

Preserve the installed folder and open stdio processes during updates. When a client has already lost a handle, recover a fresh project list, identity and path through the bundled Rust client. Check a read before any new edit. Never replay an interrupted write. A stopped process cannot reclaim a pipe that the desktop client has closed.

- Test both MCP registrations independently. Verify source inventory and live mixer readback. Deny mismatched tab, identity or path. Check the read-only recovery path with the editor closed, with agent access disabled and during a package swap.
- Test host-owned reload when the host offers it. Keep the verified packaged Codex trust check and per-task grants. Never treat worker names as authorization. Track host reload separately from direct recovery.
- Keep project files free of transport credentials, provider settings and chat history. Test replay, expiry and switching tabs during a request.

## 3. Generation and agent workflows

Generation shows the destination, selected count, duration and source codec. Waveform seeking and preview stop use the independent cue voice. Reviewed imports keep full mixes separate. The [attached MCP workflow](README.md#studio-command-sequence) covers opening and closing saved tabs, workspace changes, refreshing takes, audition and import.

For every new editor action, provide a discoverable MCP command, an observable result and a test that runs without desktop input. Reuse the editor implementation. Verify target identity before writes, ignore stale responses and keep consent outside agent control. The [generation workflow](README.md#generation-over-attached-mcp) exposes job status, cancellation and recovery by job ID. Qualify paid provider responses separately with explicit cost approval. Reconcile uncertain outcomes before any retry. Each paid generation or split requires deliberate approval.

Give each agent request a visible progress state, cancel action and receipt with changed track names, previous values and verified results. Preserve receipts per project across view changes. Test Codex and Claude with identical scoped tasks on a disposable copy. Verify no unintended mixer, transport or device changes.

## 4. Mastering and performance

Use the same premaster, common processing chain and limiter drive for comparisons. Match integrated loudness and compensate measured latency for listening. Show LUFS, true peak, range, bypass and latency in the workspace. Compare the native chain with the installed hosted limiter at multiple buffer sizes. Report callback deadlines, underruns and UI frame times independently from offline render time. Move repeated enumeration and JSON work out of frame drawing where profiling indicates a cost.

## 5. Release checks

Build from a clean fork branch based on the latest reviewed upstream revision. Run UI, attachment, grant, source and stock-project round-trip tests. Verify a saved copy opens in stock Suhina with the same clips and devices, and compare the rendered audio. Stage matching binaries, capture hashes, preserve rollback files and keep the client processes running. Confirm a single editor, restored tabs and both provider controls before reporting live verification. Keep private audio and user settings out of Git.
