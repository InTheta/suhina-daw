---
description: Pressure mix review, elapsed time, Break Lab clip transfers and Dub Roll
read_when: Pressure, mix review, Break Lab, Dub Roll, elapsed time, loop hold, triplets
type: spec
status: current
last_verified: 2026-12-23
covers:
  - crates/ui/src/app/pressure.rs
  - crates/ui/src/app/pressure/studio.rs
  - crates/ui/src/app/pressure/workspaces.rs
  - crates/ui/src/app/pressure/workspaces/preview.rs
  - crates/ui/src/app/pressure/workspaces/transport.rs
  - crates/ui/src/app/pressure/workspaces/tasks.rs
  - crates/ui/src/arrangement/arrangement_view/elapsed.rs
  - devices/dub-roll/src/lib.rs
  - devices/dub-roll/panel.json
  - crates/ipc/src/agent_peer.rs
---
# Pressure mix review in Suhina

Pressure opens with the full timeline width. F10 or the application bar toggles a right side panel. Closing it returns its width to the DAW.
The panel samples mixer levels during playback on the UI thread. Freeze a report for review.
A project switch or edit invalidates the report. Solo, automated volume, frozen and nonregular
channels are protected. One deliberate apply runs one undoable mixer command. External review
requires explicit consent and sends the typed request, protection flags, role labels, levels and numeric track identifiers.
No browser, network or model is required to edit or review locally.

## Suno MCP

The Suno MCP view in the F10 panel uses the launcher's helper and the existing Codex OAuth
session. Opening the view sends nothing. A button requests account usage or recent song titles.
When authentication is required the user can start browser sign-in. These actions run off the UI
thread and send no project data. They cannot generate music or spend credits.

Recent songs lists up to 24 results. Prepare stages an unlocked audio request
for review in Create without authorising a charge. Link file accepts an absolute path to the
user's own local audio for the current list. Drag a ready song to use the browser's
ordinary audio drop targets, snap and undo. Downloading alone never adds a clip.

## Live comparison

track.previewMix takes a tracks list and an equally long list of relative fader values in dB.
The session builds a temporary playback graph from the current project. The stored mixer,
save, export and undo history retain A. The audition rejects a solo, an active take, frozen,
muted or volume-automated channels, returns and groups, repeated channels and trims beyond
two dB. track.endPreviewMix restores the project graph. Ordinary edits or undo cancel B.
The UI also ends B when the side panel closes. Apply uses track.setMixerValues as one edit.
Four temporary pins retain relative trims and their comments in the current panel report only.
This is direct monitoring without a compensating master gain. The external review server
still exposes only current_mix. It cannot execute preview or apply commands.

## Arrangement audio into Break Lab on Windows

Open the floating Break Lab editor and drag an audio clip by its title onto the waveform.
The editor accepts 0.05 to 20 seconds. Split longer clips first. The transfer renders
the grabbed clip with its current offset, looping, gain, warp and fades before track effects.
Pressure cancels the lane move and starts a Windows file copy drag. WAVs are kept
in Break Lab Transfers next to the project, or in the temporary folder for an unsaved set.

## Time display

Hover the Arrangement bar numbers or drag vertically to show the magnifier.
The lower clock follows the tempo map. It shows minutes and seconds, adds hours
on longer sets and shows milliseconds at fine zoom. The readout shows the
transport position and arrangement end, or the time under the mouse on the strip.
The end includes markers and loop braces but excludes render tails.

## Dub Roll

Add the native **Dub Roll** audio effect to a vocal, drum or instrument track.
Start playback and let the desired sound pass through it. Press **Hold** to
repeat the most recent division. Select 1/2 through 1/64 notes and turn on
**Triplet** for two thirds of that length. **Move** scans back through the
captured signal at the next repeat boundary, up to four beats in eight seconds
of stereo history. Release Hold to return to the input. History is transient.
Playback from a seek needs the source audio before a hold to refill the buffer.

Turn **Filter** left for low pass or right for high pass. **Auto** sets sweep
depth and the second menu sets cycle length in beats or four-beat bars.
**Drive** rounds peaks, **Dub Echo** adds a filtered stereo dotted-eighth repeat
and **Feedback** controls its decay. **Mix** blends the effect with the source.

MCP uses device.add with id dub-roll, then device.setParam and device.setAutomation.
The parameter IDs in order are hold, division, triplet, move, filter, resonance,
auto, cycle, drive, echo, feedback and mix. Division and cycle choices start at
zero. For a rising roll, automate division from 1 to 2 to 3, briefly enable triplet,
then release hold on the downbeat. Use the same processing after a slicer or on a
sample track. No separate MIDI trigger or third-party instrument is required.

## Local agent prompts on Windows

The direct Codex desktop MCP connection can be allowed once, for this running
session, or on future launches. The app checks the Windows named-pipe peer,
the CLI next to the running app, and its live parent’s package family, image
and start time. Client-provided names are display text only. A script,
a different executable or a failed identity check only gets one-off approval.
This assumes a trusted local installation and OS account. It does not protect
against replacement of the CLI or manipulation of local processes.

Session or persistent consent covers other waiting connections with the same
verified identity. Clear **Always allow Codex** in the Agents settings to
prompt again for future connections. Disconnect a current connection in
the control bar. Turning off agent access ends current connections and clears
session approval. File write permissions still apply independently.

## Arrangement versions in Pressure

In the F10 panel, capture A before editing. Split, move or trim clips,
then capture B. Save the project to keep both versions. The two slots live in
the native project extensions. Each stores the timeline, including take lanes
and markers. Both use the current mixer, tempo map and shared source content.
They do not duplicate audio. Removing a referenced track or clip source can
make a version unavailable. The editor validates the timeline before use.

Select A or B to hear it at the running transport position. The engine schedules
a graph transition, allowing about 80 ms of lead time for audio that requires
preparation. Return to Current or hide the panel to leave the preview. Save and
export use Current. Restore makes the auditioned timeline editable and returns
to Current. Undo reverses capture, replacement or restoration. Switching the
preview leaves the edit history alone.

For MCP, use the explicit project ID from `project.list` for each command.
Call `arrangement.captureVersion` with `slot` A or B and set `replace` to true
only when replacing a capture. Read `arrangement.versions` for clip counts and
the selected preview. Call `arrangement.auditionVersion` with A, B or Current
during playback, or `arrangement.restoreVersion` with A or B to edit a version.
Use `project.save` to persist changes. Stop recording and end any mix preview
before comparing.

## Reconnect Codex after Pressure restarts

Keep the same `suhina-cli mcp --attach` process running. After a disconnect,
call `project.list` first. The bridge waits up to 30 seconds for the desktop
endpoint, repeats the client's discovery or initialization handshake and waits
for the new tab list. Pressure still checks the connection's identity and asks
for approval when needed. Match the saved path in the fresh list, then call
`project.info` with the new ID before editing. A numeric ID can refer to a
different project after a restart.

An interrupted command may already have taken effect. The bridge never retries
it. Inspect the project before deciding whether to repeat an edit. If Codex
started the bridge before a CLI update, reconnect the MCP server once to load
the installed executable. Restarting Pressure alone keeps that old CLI running.

## Studio workspace

F10 has Stems, Suno, Create, Agents and Master views. Local audio is staged outside
the project. Selection is per take. Add uses the browser's guarded new-track drop
at beat zero with separate lanes. A completed provider job never edits a project.
Suno retrieval uses existing group and clip IDs and does not authorize credit use.
Suno and Lyria prompt jobs require a separate per-request cost confirmation.
The model receives the prompt without project audio. See the [attached generation
commands](../../pressure-runtime/README.md#generation-over-attached-mcp) for how
to query job receipts, cancel, recover after restart and audition a result. Master lists the current Main chain and
appends a chosen built-in or an enabled effect from plugin.list using device.add
or device.addPlugin. Comparisons lock these edits.

Stem import sets `clip.addFiles` to `warp: "off"` to preserve original speed across parts, even with conflicting tempo metadata.

## Native Studio mode

The Studio launcher enables an application-wide workspace switcher. With tab restoration selected and no tabs to restore it starts with a blank project. Arrangement retains
the upstream editor and F10 drawer. Generation focuses the native browser and opens Create below the timeline.
Agents separates frozen meter review from explicitly authorized live MCP tasks.
Mastering uses the current Main channel with device.add, device.addPlugin,
device.read, device.setParam and device.setEnabled. The workspace and provider state
stay outside the project format. The companion pressure-runtime is a separate Cargo
workspace and runs on worker threads. Its source MCP server cannot authorize spending.

Live control checks project.list, project.info, the active ID and source before each
operation. Native connection decisions still apply. Track names, mixer data and clip
positions may be shared, never source paths or audio. Each task allows up to twelve
bounded edits. The receipt records successful commands. Partial edits remain undoable.

### Playback responsiveness

The Main parameter list only constructs rows in or near the viewport.
Built-ins use the registered controls and live project values, and embedded
graphs retain the session’s parameter conversion. Refreshing the editor
does not build a full parameter command response for each built-in or
serialize the project track list for the Agents view. The mixer sampler
reads transport and levels directly from the engine monitors. Full-workspace
meters request a redraw every 33 ms during playback, even with an idle
pointer. The editor schedules no continuous frame loop for stopped meters.

Use [live timing over MCP](../../pressure-runtime/README.md#live-timing-over-attached-mcp)
to distinguish an expensive frame from an audio underrun, a late plug-in or
signal-path delay. A longer compensation path does not by itself imply a miss.

### Controls and narrow windows

Generation keeps the editor transport. Agents and Mastering share a compact transport. Play becomes Pause while
running. Pause uses transport.stop with return set to here, which also ends an
active take. Stop follows the editor's normal return behavior. Record uses the
Arrangement recorder and Undo uses the session history. The main stereo meter
has a separate bounded region and stacks below the icons in compact windows.

Panes reflow to two columns at 740 available points and three at 1110. The
page scrolls vertically. Search, refresh, file linking and adding prepared
audio have icon targets with names and hover hints. Add to arrangement uses
the same guarded stem import for prepared songs and selected files.

Press F6 outside a text field to focus the current workspace. Left and Right
cycle through Arrangement, Generation, Agents and Mastering. Tab and Shift+Tab
move focus through the full workspace controls. Page Down and Page Up reveal
the lower rows. With multiple projects open, use the second row or Ctrl+Tab
to change projects without changing workspace. Changing projects cancels a
pending task and clears the previous draft and approval.

The record control needs a running output and an armed track. During recording
the transport shows Recording and keeps Stop available. Disabled controls
explain their prerequisites on hover. Stem rows shorten long names in the
middle and keep the original name available to assistive technology.

For a repeatable headless Windows check run
`suhina-theme-render suhina-studio --studio-matrix --out studio-previews`.
The four synthetic scenes cover 480, 777 and 1440 logical points at 90%,
100%, 125% and 150%. They use simulated meter levels and local fixture data.
Each combination generates a composited image and a raw PNG. Physical window
and keyboard checks are separate.

### Client recovery

The native recovery client opens a fresh MCP connection through the installed
sibling CLI. It lists tabs, reads the active project and checks a supplied
target before issuing a new project command. No provider runs and no failed
command is replayed. A dead host-owned stdio handle is separate from this new
connection. The host must reload its own registration to replace that handle.

## Audition and import local takes

In the browser, open Takes and choose a file or drag across its waveform to hear
a specific section. The cue uses the browser preview voice and leaves arrangement
playback and selection alone. Peak envelopes load in the background for the first
128 available files of the active take. A missing or unreadable file has no
invented waveform. Source and codec are separate. A WAV container cannot prove
lossless ancestry.

Select the stems to keep, check the destination, then add them together. Each
goes on its own track with warp off. Drop the group at a beat or pass an optional start beat to the approved import command. The default start is zero. One Undo removes the group.
Full mixes are separate and imported individually. The optional `requireAll`
on `clip.addFiles` rejects skipped inputs for Studio. Omit it for stock behavior.

Approved attached MCP clients can operate the same picker. See the
[Studio command sequence](../../pressure-runtime/README.md#studio-command-sequence).

## Browse and organize local audio

In the native browser, open Collections. Choose **Load stems…** for one set of parts or
**Load tracks…** to keep songs separate. Select WAV or MP3 files in the system
picker. Review the filenames, edit the collection name and choose **Save to
library**. Studio copies verified audio into Music/Pressure/Local. The originals
stay where they are. Use a new name for each collection.

Search for a collection or filename. Expand a take and select up to 16 stems
or a single track. Loading files into the library leaves the project alone.
Press Shift+Left or Shift+Right to seek in a sample preview.

## Suno in the browser

Takes, Collections, Suno and Lyria are places in the normal browser. Suno
uses a separate search scope. Search text in a local folder stays local.
Browse songs, liked items, workspaces, playlists and albums. Only ready local
files can be dragged or previewed. Use the song menu to prepare an unlocked
WAV or MP3, inspect known stem splits, or set up a new Create request. The
first known split is offered in the menu. A specific split can be addressed
by its song and group IDs over MCP. Unavailable split IDs cannot be inferred
from a title. The clip menu can reference audio still in its original Suno
cache by ID. No clip audio is uploaded.

Generation opens the native detail area for Simple or Custom creation.
Save draft keeps local inputs and Save preset stores reusable settings.
Switch back to Arrangement to see clip and device controls. Paid operations
use a separate validation, review, confirmation and single submission.
See [Create requests](../../pressure-runtime/README.md#native-browser-and-create-requests).

## Mastering measurements and matched playback

Use **Measure WAV** to analyze a mono or stereo render or **Compare A/B** to
select two renders of the same mix at the same sample rate. Measurement
runs off the UI and audio threads. Each load creates fresh EBU R128 meters.
Integrated loudness needs at least 400 ms. Short-term loudness and loudness
range need three seconds. Unavailable values appear as a dash. The meter
duplicates mono into both channels. The single-file view reports the last
three seconds. A comparison shows the trailing three seconds at the cursor
in 100 ms steps. Seeking changes the window while whole-file measurements stay
fixed. Clear unloads the result. Rerender after edits to hear new settings.

Multiple stereo correlation windows estimate a constant offset up to one
second in either direction. A positive B delay means B starts later. The
monitor skips the later render's leading delay and uses the common length.
Match attenuates both to the quieter integrated level or −14 LUFS, whichever
is lower, allowing at least 1 dB of measured true-peak headroom. Manual trim
is relative to this setting and can deliberately undo the match. A common
pad keeps the estimated monitor peaks below −0.1 dBTP. The files are unchanged.

One playback cursor feeds both renders, with a 10 ms crossfade when switching.
Blind randomizes the assignment and hides filenames, levels and trims until
Reveal. Playback uses the system default stereo output independently of the
project driver and Main volume. Stop arrangement playback and recording first.
Leaving Mastering or starting transport stops the comparison. The live chain
reports the adopted graph's delay before Main and on Main in frames. Hardware
buffers and undeclared plug-in delay are outside that figure.

## Review a mastering proposal

In Mastering, stop transport and choose **Measure project**. The assistant
renders the active arrangement at 48 kHz on a worker. It reports loudness,
true-peak headroom, range, stereo correlation and the side-to-mid energy ratio.
A dash means the measurement is unavailable. The short-term reading describes
the end of the file. These are measurements of the current arrangement,
independent of any reference WAVs loaded in the comparison panel.

Describe a goal and ask Codex or Claude Code for a proposal. The signed-in
CLI receives the goal and a frozen measurement and control inventory through
a read-only tool. The model cannot audition audio, edit the project or accept
its own recommendation. Alternatively, stage a native starting chain or
choose a supported continuous parameter on an installed, running Main effect.
To try a different hosted processor, first add it explicitly on a project
copy. Review existing limiters before adding any new processor.

Check the proposed device order and parameter changes, then **Prepare A/B**.
Two temporary WAVs are rendered without changing the arrangement. The
comparison uses A for current and B for proposed until Blind randomizes them.
Switch at matched loudness and check more than one section. Unavailable
plug-ins or render warnings block comparison. Automatic alignment requires
shared audio with a reasonably constant offset. The monitor's gain correction
and trims never become mix edits.

**Discard** drops the preview. **Apply to Main** makes one undoable edit.
An intervening edit, a tab change or a change in the hosted processor state
can invalidate the review. Measure again before asking for new settings.
Saving and exporting remain separate decisions. A suggested setting is not
a guarantee that the rendered master will meet a target.

## Playback diagnostics and audio consent

Studio agents may propose a sample rate and engine buffer on the current
device. The editor owner must accept in the local window. A chat instruction,
a review ID or project access alone cannot authorize the change. Read status
after an interruption. A changed target or output invalidates the request.
The original restrictions on application settings still apply.

An isolated playback trace may observe changes to one hosted Main processor
during normal periodic state reads. Compare writable parameter IDs and values
at the measurement boundaries, report read-only movement separately and keep
the opaque state dirty indicator. Equal endpoint readings do not prove
identical internal state. Project edits, user interaction, changed devices
and failed reads invalidate a trace. Only the disposable runner may save the
result to a new temporary location. Never overwrite the input.

### Profiles and latency readings

Mastering can open Audio profiles and start a ten-second latency reading.
The reading samples the current output without changing the transport,
opening an input or resetting counters. Keep the same route, project and
transport mode. Report the driver timestamp estimate separately from the
input estimate, engine block and callback period. No physical loopback
measurement is implied. An unavailable input estimate stays unknown.

A review can request a named profile or a particular device on the existing
host. Use local approval for every apply, including saved profiles. A device
switch must not implicitly start capture. A saved profile must never be a
fallback authorization for a different route.

## Night Signal · offline listening guide

Choose **2 min demo** in the Studio navigation with transport and previews
stopped. The editor creates a fresh folder in Pressure Demos under the local
settings directory. It opens a separate project after verifying six stereo
stems at 48 kHz, 16 bars at 132 BPM. The source project stays in its tab.
Never retry an interrupted open without checking the tab list first.

The original score is generated on a worker from Rust code. The fixed
proposal cuts 2 dB at 200 Hz and adds 3 dB at 5 kHz. No model, account,
hosted plug-in or remote service participates. Review the matched renders,
switch between A and B, try Blind test, then reveal before applying.
The monitor trims never enter Main. Apply creates one undoable edit.
Undo EQ requires the same session, revision and most recent edit. Undo
can leave an unsaved indicator. The initial file stays unchanged unless
you explicitly save. Keep the WAVs beside the project when moving it.

This guided view belongs to the newly opened demo tab. A regular project
opened from its saved file remains an editable stock session. The audio
and score carry CC0-1.0, with provenance and license in the demo folder.
