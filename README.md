<img src="assets/logo.png" width="96" alt="Tacet logo">

# Tacet

A small Windows and Mac app that cleans up your microphone before Discord (or anything else) hears it.
The Mac version is new and untested so far; it has everything except plugins.

- Noise removal with RNNoise (light) or DeepFilterNet (a cleaner voice in loud rooms, for more CPU).
  You set the most it takes away, how much of it works in each of five ranges, how much more goes
  between words, and how firmly it keeps held notes and whispers
- Light: about 1% of one CPU core in the tray with RNNoise, 2% with DeepFilterNet; with the window
  open about 4 to 7% and 8 to 14% (a fast desktop PC, the usual effects on). DeepFilterNet rests
  while the room is silent
- Echo cancellation (WebRTC AEC3, for speakers or open-back headphones). It can listen to everything
  you hear except Tacet, so hearing yourself doesn't cancel your own voice
- Keeps your voice out of screen shares: Tacet takes VB-Cable for itself (exclusive mode), so a
  Discord screen share with sound doesn't send your voice a second time
- Gate, which knows the difference between singing and fan hum, so long held notes aren't cut
  off. Its Level mode opens for anything loud enough. Threshold, how much lower it closes, floor,
  ratio (from a gentle expander to a full gate), knee, timing and look ahead, and filters on what it
  goes by
- Teach the gate noises to mute (keyboard, fan) and your own voice, which it never cuts
- Auto level, by loudness (LUFS) or by plain level, with a limit on how far and how fast it goes
- EQ, parametric, with up to 24 bands: ten shapes, slopes up to 96 dB per octave and brickwall
  cuts. A band can be dynamic (its gain moves when its sound gets loud) or spectral (only the narrow
  bits that stick out move). Match adds bands that bring your voice towards the tone of a WAV file
- De-esser, by a set level or by how loud you're talking. It cuts the top end, one range or the
  whole voice
- Compressor with eight styles, knee, range, hold, look ahead, mix, auto gain, a lift for quiet
  words and filters on what it goes by
- Warmth adds harmonics, with five curves and a choice of which range gets driven. Air lifts the top
  end and backs off on S sounds
- Limiter at the end that is always on, with ceiling, release, a soft corner, look ahead and
  true peak
- Hear myself plays your own voice to you: raw, straight from the mic for the shortest delay, or
  cleaned, as the others get it. It has its own volume, which only you hear, and says how late you
  hear yourself. (A screen share with sound picks it up too: Windows can't leave one app out.) If
  there may be a faster way for your mic and headphones (smaller steps in Windows,
  or your interface's own ASIO driver), Tacet offers it, tries it for 30 seconds only when you say
  so, and goes back if your mic suffers. Output → Set it up by hand picks the way, channels and size
- Live graphs, most of which you can drag. With Hear myself on Cleaned, hold a button to hear only
  what an effect takes away, adds or listens to (others hear silence meanwhile). Controls that add
  delay show how much
- Smart setup: it listens to your room, then waits word by word while you read a few lines, as slowly
  as you like. That sets the main controls for your voice, tried on what you read so your loudest
  words stay clear of the limiter. Undo, and a Suggest button in each effect
- Record 10 seconds, then compare the original with the processed version
- Setup walks you through your mic (and which input of an audio interface it's on), VB-Cable,
  headphones or speakers, then Smart setup. A banner says what to fix when something's off
- One list shows every step your voice goes through, with its live reading and its switch; a click
  opens its graph and controls. Drag the effects into another order, add more with +, and find any
  setting by name with Ctrl+F
- The bar at the bottom is always there: the levels in and out, Hear myself, and what the others
  get: mute, hold to bypass and Loudness for others
- Mute stays on through a restart or an update, until you unmute
- Presets for the whole sound, and undo for everything
- Dark or light like Windows, in mint, blue, graphite or Windows' own accent colour
- Lives in the tray, can start with Windows, reconnects if the mic is unplugged
- The logo in the tray is mint, and amber and struck through while you're muted

## Easy view and Detailed view

The list above is Detailed view, the whole window. Easy view is a small one with just the basics. It
says whether you sound right to others and what to do if you don't, and has your mic, headphones or
speakers, and how much background noise goes. You can also record yourself to hear how you sound,
hear yourself while you talk, and tune Tacet to your voice. "Detailed view" at its bottom opens the
whole window; Settings → Look → Easy view goes back. Both use the same settings, so your sound stays
the same.

If you're new, Tacet starts in Easy view with three steps: your mic and what you listen on, the
virtual cable, and what to set in Discord. From then on it starts with Windows, so Discord always has
its mic, and updates by itself (not on a Mac). The last step has a switch for the updates, Settings
has both. If you already have settings, you skip the steps and stay in Detailed view.

## Install

Download `Tacet-Setup.exe` from the [latest release](../../releases/latest) and run it. It
installs for your account only (no admin needed) in `%LOCALAPPDATA%\MicClean` and adds a Start menu
entry. (Tacet was called MicClean before. Its folders, its program file and this repository keep that
name, so installed copies go on working.) Windows will probably show "Windows protected your PC"
because the installer isn't code-signed. Choose More info, then Run anyway. The checksum for each download is published next
to it. To remove Tacet, use Settings → Apps; your settings stay in `%APPDATA%\MicClean` (delete
that folder too to remove them).

On a Mac (macOS 14.2 or later), download `Tacet.dmg`, open it and drag Tacet into
Applications. The app isn't signed with an Apple Developer ID, so macOS refuses it the first time:
go to System Settings → Privacy & Security and choose Open Anyway. Tacet then asks for the microphone,
and for system audio recording if you turn on echo cancellation. Settings live in
`~/Library/Application Support/MicClean`.

If MicClean is already on your Mac, quit it, delete MicClean.app from Applications, then open Tacet
once: it finds your settings, and Open at login starts it instead.

On Windows, installing and updating are done by [Velopack](https://velopack.io). The installed copy
checks GitHub once a day for new versions and updates with one click, or by itself once you aren't
talking; both can be turned off in Settings. If an update can't be installed, the version you had
keeps running. Velopack's own log is `%LOCALAPPDATA%\velopack\velopack_MicClean.log`. On a Mac, the
copy in Applications checks GitHub too, and Download in Settings gets the new `Tacet.dmg`, to drag
in over the old one. Your settings are copied to the `backups` folder in
the settings folder above (the last 10 versions), and a damaged settings file is replaced by the
newest copy.

Coming from 0.11 or older: its update to 0.12.0 moves the app over to Velopack by itself. On
Windows the old copy in `%LOCALAPPDATA%\Programs\MicClean` is removed, with its Start menu and
Settings → Apps entries, and "Start with Windows" moves to the new copy. Your settings are kept.
Nothing changes on a Mac.

## Use it with Discord

Tacet sends its output to a virtual cable. Install the free [VB-Cable](https://vb-audio.com/Cable/)
(not bundled, its license doesn't allow that). The first start walks you through it, and so does Setup
(F9) in Detailed view. The steps for Discord itself are there too, under "Set up Discord or OBS" (Show
steps) on the output's page, the last step in the list.

On a Mac, Tacet brings its own virtual device, "Tacet": Setup's Install button adds it (macOS asks
for your password once, and all sound pauses for a moment while Core Audio restarts). Then pick
Tacet as Discord's mic. To remove the device later:
`sudo rm -rf /Library/Audio/Plug-Ins/HAL/MicClean.driver && sudo killall coreaudiod`. A device you
installed before the new name is still called MicClean and works as it is; to rename it, remove it that
way and press Install again.

## Build

Needs Rust (MSVC toolchain) and the Windows SDK.

Packaging for Windows uses Velopack's `vpk`, pinned in `dotnet-tools.json` to the same version as
the `velopack` crate (`dotnet tool restore` fetches it), so it also needs the .NET SDK, 8 or newer.

```
cargo test
./build-installer.ps1      # dist\releases: Tacet-Setup.exe and the update feed
```

On a Mac (Xcode command line tools, `rustup target add aarch64-apple-darwin x86_64-apple-darwin`):

```
cargo test
bash build-mac.sh          # dist/Tacet.dmg, Apple Silicon and Intel
```

One-click updates on a Mac aren't switched on yet: `MICCLEAN_MAC_UPDATES=1 bash build-mac.sh` builds
the app with them (the `mac-updates` feature) and packs it with `vpk` into dist/releases
(`MicClean-osx-Setup.pkg` and the update feed). It hasn't been tried on a Mac, and releases don't
publish it.

`build-installer.ps1` also makes the one-time bridge from 0.11 and older (`dist\MicClean-Setup.exe`),
published with 0.12.0 only. `build-installer-old.ps1` and `build-mac-old.sh` are the scripts from
before Velopack, kept for now; what they build doesn't update itself.

To try an update without publishing anything, set `MICCLEAN_TEST_FEED` to an empty folder and run
the build script. It builds "Tacet Test", a separate app beside the real Tacet (its own
settings and install, no audio) that updates from that folder. Install it with
`TacetTest-Setup.exe` (or, for one-click updates on a Mac, `MicCleanTest-osx-Setup.pkg`) from that
folder, raise the version in `Cargo.toml` and build again: that publishes the update to the folder.

Both noise removal engines are written in this repo (`src/rnn.rs`, `src/dfn.rs`) and run the original
weights, in `assets`. Only the tests use the original libraries (nnnoiseless, and deep_filter from
DeepFilterNet's GitHub repo), to compare with. `tools/dfn3/pack.py` writes `assets/dfn3.bin` from
DeepFilterNet's model; you only need it (Python, numpy and onnx) to change that file.
`tools/follow/make.py` trains `assets/follow.bin`, which follows you reading Smart setup's text, on
recordings of people reading books (LibriSpeech, CC BY 4.0).

`licenses.ps1` rewrites `THIRD-PARTY-NOTICES.txt` (shown in Settings) from the license files of every
library in the exe, and of the two the noise removal weights come from. `build-installer.ps1` runs it;
run it yourself after changing dependencies.

A release (the Windows installer and update feed, and the Mac disk image) is built by pushing a tag that
matches the version in `Cargo.toml`, e.g. `git tag v0.2.0 && git push --tags`. Running the Release workflow
by hand (Actions → Release → Run workflow, or `gh workflow run release.yml --ref <branch>`) is a dry run:
it builds and tests everything and keeps it as workflow artifacts, without publishing anything.

## About this code

Most of this project was written with AI assistance (Claude, by Anthropic), directed and tested by its
author. The audio chain has unit tests; things that need real hardware (echo cancellation, device
reconnects, the installer prompts) are tested by hand.

ASIO is a trademark of Steinberg Media Technologies GmbH.
