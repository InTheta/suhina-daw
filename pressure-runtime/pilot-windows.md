# Pressure Studio for Windows x64

This portable preview is for private testing. Keep the archives, recordings and project
copies local. The Git commit identifies the source snapshot. The packager accepts prebuilt
programs and cannot prove which sources produced them. It does not sign or install anything.
There is no 32-bit plug-in bridge in this preview.

## Prepare the build

Use a clean checkout of the reviewed commit on Windows x64 with the pinned Rust toolchain,
MSVC C++ build tools, the Windows SDK, Git and Python 3.11 or later. For a default-feature
rebuild from the source ZIP, extract into an empty directory and run from its root.

~~~powershell
cargo build --release --locked -p suhina -p suhina-cli -p suhina-plugin-host -p suhina-lua-runner
cargo build --release --locked --manifest-path pressure-runtime/Cargo.toml
~~~

With default Cargo target directories, copy target/release/suhina.exe as Pressure.exe,
along with suhina-cli.exe, suhina-plugin-host.exe and suhina-lua-runner.exe. Add
pressure-runtime/target/release/pressure-runtime.exe. Keep these five files in a fresh
candidate folder. For custom target directories collect the matching artifacts there.
Record compiler versions, build flags, target and feature selection for each build.
The default commands make no ASIO claim. See docs/releasing.md for upstream feature and
runtime choices. Check that all five artifacts came from the same reviewed source before
sharing a build. Rebuild in a clean environment with compiler path remapping and scan for
embedded account names and private paths before distribution.

## Stage and verify

From the reviewed Git checkout run the following, adjusting the two sibling paths.
The output directory must be new. Only the five named executable files come from the
candidate directory. Source, notices, this guide and Faust libraries come from Git HEAD.
Inspect tracked content first. A filename filter cannot detect all secrets. Changes in
the working directory and index are excluded from the source snapshot.

~~~powershell
python -B pressure-runtime/pilot-package-test.py -v
python pressure-runtime/pilot-package.py stage --candidate ../candidate --out ../preview
~~~

Record the printed manifest SHA-256 separately in a trusted build record. Use a trusted
copy of the verification script and the recorded digest. A checksum sent alongside a
download cannot establish who produced it.

~~~powershell
python pressure-runtime/pilot-package.py verify ../preview --sha256 YOUR_RECORDED_DIGEST
~~~

Stop on any failure. Verification checks the exact three-file inventory, both ZIP
digests, source commit label, source integrity, application files and per-program hashes.
To test repeatability, stage twice into different new folders with unchanged inputs and
identical Git, Python and compression library versions. Compare the printed digests.
This checks packaging reproducibility only.

## Try the demo and restore

1. Use a separate Windows test profile. Save and exit the editor. Retain the previous
   verified bundle and copy the full project directory including media and backups.
   Record the previous program path and any client settings. Keep the original untouched.
2. Extract pressure-windows-x64.zip to a new empty folder beside the old installation.
   Keep all files together. Leave the registered installation and attached clients alone.
   Check suhina-cli.exe --version, then open Pressure.exe offline. Open the included
   demo, compare at matched loudness and discard the preview. Save only to a new copy.
3. Reopen the saved copy and check the timeline, media, routing and playback. Test a
   project with an unavailable plug-in on a disposable copy. Record any missing state.
4. To roll back, exit the preview and verify the prior bundle against its own digest.
   Start that version from its original folder and open the untouched project backup.
   Verify that the original plays. A newer save may be incompatible with an older build.
   Switching executables cannot undo changes to a project or shared profile.
5. If testing an in-place update separately, follow pressure-runtime/README.md in the
   source ZIP. The updater handles executables only and backs up changed files only.
   Preserve a full prior installation including resources and client configuration.
   Never terminate client-owned processes. Check both existing and newly connected
   clients, confirm project identity again, and inspect interrupted edits before retrying.

## Evidence required before a pilot

- Run install, offline launch, missing plug-in, upgrade, downgrade, restore and client
  continuity checks on two clean profiles. Record OS, device, driver, sample rate,
  buffer, build digest and results. Require three uninterrupted 20-minute stock sessions
  with zero dropouts per supported configuration. Log each failure.
- Test paid providers separately only with a pre-agreed budget. Keep account data,
  receipts, private provider footage and generated takes outside public materials.
  Use cleared original CC0 demo material for public examples. Review credits, source
  correspondence, notices, dependencies, branding, provider permissions, signing,
  support contact and recovery instructions before publication.
- Test website downloads against a trusted digest, HTTPS, media seeking and captions.
  Observe five producers starting fresh. Record time to matched comparison, restoration
  and friction. Target four unaided comparisons within five minutes and five restores.
  Ask which project they reopened one week later. Do not infer these results from a
  package check.
