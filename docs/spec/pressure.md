# Pressure mix review in Suhina

Pressure opens with the full timeline width. F10 or the application bar toggles a right side panel. Closing it returns its width to the DAW.
The panel samples mixer levels during playback on the UI thread. Freeze a report for review.
A project switch or edit invalidates the report. Solo, automated volume, frozen and nonregular
channels are protected. One deliberate apply runs one undoable mixer command. External review
requires explicit consent and sends the typed request, protection flags, role labels, levels and numeric track identifiers.
No browser, network or model is required to edit or review locally.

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
